//! Managed weak handles and conditional reachability, owned by a managed
//! wrapper identity. None of these native identities is an ordinary root.
use super::*;

#[derive(Debug)]
pub(super) struct ManagedWeakTarget {
    pub target: Option<ObjectRef>,
    pub track_resurrection: bool,
}

#[derive(Debug, Default)]
pub(super) struct EphemeronEntry {
    pub value: Option<ObjectRef>,
    pub ordinal: i64,
}

#[derive(Debug, Default)]
pub(super) struct EphemeronTable {
    pub entries: HashMap<ObjectRef, EphemeronEntry>,
    pub order: Vec<(i64, ObjectRef)>,
    next_ordinal: i64,
}

impl Heap {
    pub(crate) fn initialize_managed_weak(
        &mut self,
        owner: ObjectRef,
        target: Option<ObjectRef>,
        track_resurrection: bool,
    ) -> Result<()> {
        self.index(owner)?;
        if let Some(target) = target {
            self.index(target)?;
        }
        self.weak_targets
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        self.weak_targets.insert(
            owner,
            ManagedWeakTarget {
                target,
                track_resurrection,
            },
        );
        Ok(())
    }

    pub(crate) fn managed_weak_target(&self, owner: ObjectRef) -> Result<Option<ObjectRef>> {
        self.index(owner)?;
        self.weak_targets
            .get(&owner)
            .map(|entry| entry.target)
            .ok_or_else(|| Error::InvalidProgram("uninitialized managed weak reference".into()))
    }

    pub(crate) fn managed_weak_tracks_resurrection(&self, owner: ObjectRef) -> Result<bool> {
        self.index(owner)?;
        self.weak_targets
            .get(&owner)
            .map(|entry| entry.track_resurrection)
            .ok_or_else(|| Error::InvalidProgram("uninitialized managed weak reference".into()))
    }

    pub(crate) fn set_managed_weak_target(
        &mut self,
        owner: ObjectRef,
        target: Option<ObjectRef>,
    ) -> Result<()> {
        self.index(owner)?;
        if let Some(target) = target {
            self.index(target)?;
        }
        let entry = self
            .weak_targets
            .get_mut(&owner)
            .ok_or_else(|| Error::InvalidProgram("uninitialized managed weak reference".into()))?;
        entry.target = target;
        Ok(())
    }

    pub(crate) fn initialize_ephemeron_table(&mut self, owner: ObjectRef) -> Result<()> {
        self.index(owner)?;
        self.ephemerons
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        self.ephemerons.insert(owner, EphemeronTable::default());
        Ok(())
    }

    pub(crate) fn ephemeron_get(
        &self,
        owner: ObjectRef,
        key: ObjectRef,
    ) -> Result<Option<Option<ObjectRef>>> {
        self.index(owner)?;
        self.index(key)?;
        let table = self
            .ephemerons
            .get(&owner)
            .ok_or_else(|| Error::InvalidProgram("uninitialized conditional weak table".into()))?;
        Ok(table.entries.get(&key).map(|entry| entry.value))
    }

    /// Insert by object identity, or update when requested. Returns whether a
    /// new entry was inserted; null is an ordinary, present value.
    pub(crate) fn ephemeron_insert(
        &mut self,
        owner: ObjectRef,
        key: ObjectRef,
        value: Option<ObjectRef>,
        update: bool,
    ) -> Result<bool> {
        self.index(owner)?;
        self.index(key)?;
        if let Some(value) = value {
            self.index(value)?;
        }
        let table = self
            .ephemerons
            .get_mut(&owner)
            .ok_or_else(|| Error::InvalidProgram("uninitialized conditional weak table".into()))?;
        if let Some(stored) = table.entries.get_mut(&key) {
            if update {
                stored.value = value;
            }
            return Ok(false);
        }
        table
            .entries
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        table
            .order
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let ordinal = table.next_ordinal;
        let next = ordinal.checked_add(1).ok_or_else(|| {
            Error::ResourceLimit("conditional weak table insertion identity exhausted".into())
        })?;
        table.entries.insert(key, EphemeronEntry { value, ordinal });
        table.order.push((ordinal, key));
        table.next_ordinal = next;
        Ok(true)
    }

    pub(crate) fn ephemeron_remove(&mut self, owner: ObjectRef, key: ObjectRef) -> Result<bool> {
        self.index(owner)?;
        self.index(key)?;
        let table = self
            .ephemerons
            .get_mut(&owner)
            .ok_or_else(|| Error::InvalidProgram("uninitialized conditional weak table".into()))?;
        let removed = table.entries.remove(&key).is_some();
        // Ordinals, not vector offsets, are enumerator identities. Compact
        // tombstones amortized here as well as at GC, so repeated Add/Remove
        // on a live key cannot grow native storage without bound.
        if table.order.len() > table.entries.len().saturating_mul(2).saturating_add(64) {
            table.order.retain(|(ordinal, key)| {
                table
                    .entries
                    .get(key)
                    .is_some_and(|entry| entry.ordinal == *ordinal)
            });
        }
        Ok(removed)
    }

    pub(crate) fn ephemeron_clear(&mut self, owner: ObjectRef) -> Result<()> {
        self.index(owner)?;
        let table = self
            .ephemerons
            .get_mut(&owner)
            .ok_or_else(|| Error::InvalidProgram("uninitialized conditional weak table".into()))?;
        table.entries.clear();
        table.order.clear();
        // Do not reset the ordinal: existing enumerators must exclude all
        // subsequent additions even after Clear or a resize.
        Ok(())
    }

    pub(crate) fn ephemeron_enumeration_limit(&self, owner: ObjectRef) -> Result<i64> {
        self.index(owner)?;
        Ok(self
            .ephemerons
            .get(&owner)
            .ok_or_else(|| Error::InvalidProgram("uninitialized conditional weak table".into()))?
            .next_ordinal)
    }

    pub(crate) fn ephemeron_enumeration_empty(&self, owner: ObjectRef) -> Result<bool> {
        self.index(owner)?;
        Ok(self
            .ephemerons
            .get(&owner)
            .ok_or_else(|| Error::InvalidProgram("uninitialized conditional weak table".into()))?
            .order
            .is_empty())
    }

    pub(crate) fn ephemeron_next(
        &self,
        owner: ObjectRef,
        after: i64,
        limit: i64,
    ) -> Result<Option<(i64, ObjectRef, Option<ObjectRef>)>> {
        self.index(owner)?;
        let table = self
            .ephemerons
            .get(&owner)
            .ok_or_else(|| Error::InvalidProgram("uninitialized conditional weak table".into()))?;
        let start = table
            .order
            .partition_point(|(ordinal, _)| *ordinal <= after);
        for &(ordinal, key) in &table.order[start..] {
            if ordinal >= limit {
                break;
            }
            if let Some(entry) = table
                .entries
                .get(&key)
                .filter(|entry| entry.ordinal == ordinal)
            {
                return Ok(Some((ordinal, key, entry.value)));
            }
        }
        Ok(None)
    }

    /// Drain strong edges and ephemerons to a fixed point. Indexing conditional
    /// edges by both prerequisites gives linear work in objects and entries,
    /// including cross-table chains, instead of repeatedly scanning all pairs.
    pub(super) fn mark_with_ephemerons(
        &self,
        marked: &mut [bool],
        pending: &mut Vec<ObjectRef>,
        dependencies: &HashMap<ObjectRef, Vec<(ObjectRef, ObjectRef, Option<ObjectRef>)>>,
        metadata: &MetadataRoots,
    ) -> Result<()> {
        while let Some(object) = pending.pop() {
            let index = self.index(object)?;
            if marked[index] {
                continue;
            }
            marked[index] = true;
            self.visit_children(
                self.slots[index].data.as_ref().expect("validated occupied slot"),
                |child| pending.push(child),
            );
            metadata.object_roots(object,
                self.slots[index].data.as_ref().expect("validated occupied slot"), pending);
            if let Some(edges) = (!dependencies.is_empty()).then(|| dependencies.get(&object)).flatten() {
                for &(owner, key, value) in edges {
                    let owner_index = self.index(owner)?;
                    let key_index = self.index(key)?;
                    if marked[owner_index] && marked[key_index] {
                        if let Some(value) = value {
                            pending.push(value);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
