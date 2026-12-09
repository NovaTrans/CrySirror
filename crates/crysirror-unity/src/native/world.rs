// SPDX-License-Identifier: MPL-2.0
//! Native object registry of a standalone player: every `UnityEngine.Object`
//! with its managed wrapper, the GameObject/Transform hierarchy, components,
//! scripts, assets and loaded scenes. Instance ids are the registry keys;
//! `m_CachedPtr` holds the id while the native object is alive.
use crate::managed::Fields;
use crysirror_dotnet::clr::{Error, ObjectRef, Runtime, TypeHandle, Value, heap::RootedObject};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::collections::BTreeSet;
use crysirror_dotnet::clr::fast_hash::HashMap;

/// Display label for a shared World entity. Unity permits anonymous objects and
/// arbitrarily long names; script-visible names stay on the Unity object.
pub(crate) fn entity_label(name: &str, id: i32) -> String {
    if name.is_empty() {
        return format!("Unity object {id}");
    }
    name[..name.floor_char_boundary(256.min(name.len()))].to_owned()
}

#[cfg(test)]
#[test]
fn world_labels_preserve_unity_names_within_the_service_limit() {
    assert_eq!(entity_label("", 12), "Unity object 12");
    assert_eq!(entity_label("主相机", 5), "主相机");
    assert_eq!(entity_label(&"树".repeat(90), 41), "树".repeat(85));
}

pub(crate) const CLASS_GAME_OBJECT: i32 = 1;
pub(crate) const CLASS_TRANSFORM: i32 = 4;
pub(crate) const CLASS_MONO_BEHAVIOUR: i32 = 114;
pub(crate) const CLASS_RECT_TRANSFORM: i32 = 224;

/// Scene handle of objects moved by `DontDestroyOnLoad`.
pub(crate) const PERSISTENT_SCENE: i32 = -1;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RectData {
    pub anchor_min: Vec2,
    pub anchor_max: Vec2,
    pub anchored_position: Vec2,
    pub size_delta: Vec2,
    pub pivot: Vec2,
}

impl Default for RectData {
    fn default() -> Self {
        Self {
            anchor_min: Vec2::splat(0.5),
            anchor_max: Vec2::splat(0.5),
            anchored_position: Vec2::ZERO,
            size_delta: Vec2::splat(100.0),
            pivot: Vec2::splat(0.5),
        }
    }
}

#[derive(Debug)]
pub(crate) struct GameObject {
    pub components: Vec<i32>,
    pub layer: i32,
    pub tag: String,
    pub active_self: bool,
    pub scene: i32,
}

#[derive(Debug)]
pub(crate) struct Transform {
    pub go: i32,
    pub parent: Option<i32>,
    pub children: Vec<i32>,
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub rect: Option<RectData>,
    pub has_changed: bool,
}

/// A built-in component. Its serialized fields are retained for the
/// subsystems (rendering, audio, UI) that interpret them.
#[derive(Debug)]
pub(crate) struct Component {
    pub go: i32,
    pub enabled: bool,
    pub fields: Fields,
    /// Serialized file the component came from (resolves its PPtrs).
    pub file: Option<usize>,
}

#[derive(Debug, Default)]
pub(crate) struct Script {
    pub go: Option<i32>,
    pub enabled: bool,
    pub awoken: bool,
    pub enable_called: bool,
    pub started: bool,
    pub destroying: bool,
}

#[derive(Debug)]
pub(crate) struct Asset {
    /// Serialized source and decoded fields (lazily decoded payloads such as
    /// pixels are owned by the subsystem caches keyed by instance id).
    pub source: Option<crate::native::assets::Source>,
    pub fields: Option<Fields>,
}

#[derive(Debug)]
pub(crate) enum Kind {
    GameObject(GameObject),
    Transform(Transform),
    Component(Component),
    Script(Script),
    Asset(Asset),
}

pub(crate) struct Obj {
    pub wrapper: RootedObject,
    pub class: i32,
    pub ty: TypeHandle,
    pub name: String,
    pub hide_flags: i32,
    pub kind: Kind,
    /// World revision of this object's last mutable access.
    pub rev: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct SceneInfo {
    pub handle: i32,
    pub name: String,
    pub path: String,
    pub build_index: i32,
    pub loaded: bool,
    pub source_file: Option<usize>,
    pub roots: Vec<i32>,
}

pub(crate) struct World {
    pub objects: HashMap<i32, Obj>,
    pub by_wrapper: HashMap<ObjectRef, i32>,
    pub rigidbodies: BTreeSet<i32>,
    pub physics_colliders: BTreeSet<i32>,
    /// Rigidbody2D and Collider2D components.
    pub physics_2d: BTreeSet<i32>,
    pub script_execution_order: HashMap<TypeHandle, i32>,
    next_id: i32,
    pub scenes: Vec<SceneInfo>,
    pub active_scene: i32,
    pub persistent_roots: Vec<i32>,
    next_scene: i32,
    /// Objects in creation order (component callbacks follow it).
    pub order: Vec<i32>,
    /// Native components in registration order. Stores only IDs, one per live
    /// component; enabled state and hierarchy are read at the point of use.
    component_classes: std::cell::OnceCell<HashMap<i32, Vec<i32>>>,
    pub pending_starts: BTreeSet<i32>,
    /// Screen size in pixels (root canvases are driven from it).
    pub screen: Vec2,
    /// Bumped by every mutable object access; invalidates `derived`.
    revision: u64,
    derived: std::cell::RefCell<Derived>,
    /// Bumped when objects are added/removed or a script changes owner;
    /// keys the per-message receiver lists of `lifecycle::broadcast`.
    pub membership: u64,
}

/// Hierarchy results memoized between mutations of the registry.
#[derive(Default)]
struct Derived {
    revision: u64,
    world: HashMap<i32, Mat4>,
    rect_size: HashMap<i32, Vec2>,
}

fn host(m: impl Into<String>) -> Error {
    Error::Host(m.into())
}

pub(crate) type R<T> = Result<T, Error>;

impl World {
    pub fn new() -> Self {
        Self {
            objects: HashMap::default(),
            by_wrapper: HashMap::default(),
            rigidbodies: Default::default(),
            physics_colliders: Default::default(),
            physics_2d: Default::default(),
            script_execution_order: HashMap::default(),
            next_id: -2,
            scenes: Vec::new(),
            active_scene: 0,
            persistent_roots: Vec::new(),
            next_scene: 1,
            order: Vec::new(),
            component_classes: Default::default(),
            pending_starts: Default::default(),
            screen: Vec2::new(1280.0, 720.0),
            revision: 1,
            membership: 1,
            derived: Default::default(),
        }
    }

    /// Instance ids: assets loaded from files use positive ids, runtime
    /// objects negative even ids, as in the native player.
    pub fn allocate_id(&mut self, asset: bool) -> i32 {
        if asset {
            let id = -self.next_id + 1;
            self.next_id -= 2;
            id
        } else {
            let id = self.next_id;
            self.next_id -= 2;
            id
        }
    }

    pub fn insert(
        &mut self,
        vm: &mut Runtime,
        id: i32,
        wrapper: ObjectRef,
        class: i32,
        ty: TypeHandle,
        name: String,
        kind: Kind,
    ) -> R<i32> {
        if self.objects.len() >= crate::MAX_OBJECTS {
            return Err(Error::ResourceLimit("Unity object limit".into()));
        }
        vm.set_field(wrapper, "m_CachedPtr", Value::NativeInt(id as isize))?;
        let rooted = vm.root(wrapper)?;
        self.by_wrapper.insert(wrapper, id);
        self.revision += 1;
        self.membership += 1;
        if matches!(&kind, Kind::Component(_)) {
            self.component_classes.take();
        }
        self.objects.insert(
            id,
            Obj { wrapper: rooted, class, ty, name, hide_flags: 0, kind, rev: self.revision },
        );
        if class == 54 { self.rigidbodies.insert(id); }
        if matches!(class,64|65|135|136|143|146|154) { self.physics_colliders.insert(id); }
        if crate::native::bind::physics2d::tracked_class(class) { self.physics_2d.insert(id); }
        self.order.push(id);
        Ok(id)
    }

    pub fn component_ids(&self, class: i32) -> &[i32] {
        let classes = self.component_classes.get_or_init(|| {
            let mut by_class = HashMap::<i32, Vec<i32>>::default();
            for &id in &self.order {
                if let Some(obj) = self.objects.get(&id)
                    && matches!(obj.kind, Kind::Component(_))
                {
                    by_class.entry(obj.class).or_default().push(id);
                }
            }
            by_class
        });
        classes.get(&class).map_or(&[], Vec::as_slice)
    }

    pub fn id(&self, value: &Value) -> R<i32> {
        match value {
            Value::Object(o) => self
                .by_wrapper
                .get(o)
                .copied()
                .ok_or_else(|| destroyed()),
            Value::Null => Err(null_reference()),
            other => Err(host(format!("expected a Unity object, got {}", other.kind()))),
        }
    }
    pub fn try_id(&self, value: &Value) -> Option<i32> {
        match value {
            Value::Object(o) => self.by_wrapper.get(o).copied(),
            _ => None,
        }
    }
    pub fn obj(&self, id: i32) -> R<&Obj> {
        self.objects.get(&id).ok_or_else(destroyed)
    }
    pub fn obj_mut(&mut self, id: i32) -> R<&mut Obj> {
        self.revision += 1;
        let revision = self.revision;
        let o = self.objects.get_mut(&id).ok_or_else(destroyed)?;
        o.rev = revision;
        Ok(o)
    }
    pub fn wrapper(&self, id: i32) -> R<Value> {
        Ok(Value::Object(self.obj(id)?.wrapper.object()))
    }
    pub fn wrapper_opt(&self, id: Option<i32>) -> Value {
        id.and_then(|id| self.objects.get(&id))
            .map_or(Value::Null, |o| Value::Object(o.wrapper.object()))
    }

    pub fn go(&self, id: i32) -> R<&GameObject> {
        match &self.obj(id)?.kind {
            Kind::GameObject(g) => Ok(g),
            _ => Err(host("object is not a GameObject")),
        }
    }
    pub fn go_mut(&mut self, id: i32) -> R<&mut GameObject> {
        match &mut self.obj_mut(id)?.kind {
            Kind::GameObject(g) => Ok(g),
            _ => Err(host("object is not a GameObject")),
        }
    }
    pub fn tr(&self, id: i32) -> R<&Transform> {
        match &self.obj(id)?.kind {
            Kind::Transform(t) => Ok(t),
            _ => Err(host("object is not a Transform")),
        }
    }
    pub fn tr_mut(&mut self, id: i32) -> R<&mut Transform> {
        match &mut self.obj_mut(id)?.kind {
            Kind::Transform(t) => Ok(t),
            _ => Err(host("object is not a Transform")),
        }
    }

    /// The GameObject owning a component (or the GameObject itself).
    pub fn owner(&self, id: i32) -> R<i32> {
        match &self.obj(id)?.kind {
            Kind::GameObject(_) => Ok(id),
            Kind::Transform(t) => Ok(t.go),
            Kind::Component(c) => Ok(c.go),
            Kind::Script(s) => s.go.ok_or_else(|| host("ScriptableObject has no GameObject")),
            Kind::Asset(_) => Err(host("asset has no GameObject")),
        }
    }
    pub fn transform_of(&self, go: i32) -> R<i32> {
        self.go(go)?
            .components
            .first()
            .copied()
            .ok_or_else(|| host("GameObject without Transform"))
    }

    pub fn active_in_hierarchy(&self, go: i32) -> bool {
        let mut current = Some(go);
        while let Some(g) = current {
            let Ok(data) = self.go(g) else { return false };
            if !data.active_self {
                return false;
            }
            current = self
                .transform_of(g)
                .ok()
                .and_then(|t| self.tr(t).ok())
                .and_then(|t| t.parent)
                .and_then(|p| self.tr(p).ok())
                .map(|p| p.go);
        }
        true
    }

    pub fn new_scene(&mut self, name: &str, path: &str, build_index: i32) -> i32 {
        let handle = self.next_scene;
        self.next_scene += 1;
        self.scenes.push(SceneInfo {
            handle,
            name: name.into(),
            path: path.into(),
            build_index,
            source_file: None,
            loaded: false,
            roots: Vec::new(),
        });
        handle
    }
    pub fn scene(&self, handle: i32) -> Option<&SceneInfo> {
        self.scenes.iter().find(|s| s.handle == handle)
    }
    pub fn scene_mut(&mut self, handle: i32) -> Option<&mut SceneInfo> {
        self.scenes.iter_mut().find(|s| s.handle == handle)
    }
    pub fn roots_mut(&mut self, scene: i32) -> Option<&mut Vec<i32>> {
        if scene == PERSISTENT_SCENE {
            return Some(&mut self.persistent_roots);
        }
        self.scene_mut(scene).map(|s| &mut s.roots)
    }
    pub fn roots(&self, scene: i32) -> Vec<i32> {
        if scene == PERSISTENT_SCENE {
            return self.persistent_roots.clone();
        }
        self.scene(scene).map(|s| s.roots.clone()).unwrap_or_default()
    }

    /// Size of a RectTransform's rect (parents first; a root rect uses its sizeDelta).
    /// The memo table, emptied when the registry changed since its last use.
    fn derived(&self) -> std::cell::RefMut<'_, Derived> {
        let mut d = self.derived.borrow_mut();
        if d.revision != self.revision {
            d.world.clear();
            d.rect_size.clear();
            d.revision = self.revision;
        }
        d
    }
    pub fn rect_size(&self, tr: i32) -> Vec2 {
        if let Some(&size) = self.derived().rect_size.get(&tr) {
            return size;
        }
        let size = self.rect_size_uncached(tr);
        self.derived().rect_size.insert(tr, size);
        size
    }
    fn rect_size_uncached(&self, tr: i32) -> Vec2 {
        let Ok(t) = self.tr(tr) else { return Vec2::ZERO };
        let Some(r) = &t.rect else { return Vec2::ZERO };
        match t.parent {
            Some(p) if self.tr(p).is_ok_and(|p| p.rect.is_some()) => {
                self.rect_size(p) * (r.anchor_max - r.anchor_min) + r.size_delta
            }
            _ => r.size_delta,
        }
    }

    /// `RectTransform.rect`: x, y (min corner relative to the pivot), width, height.
    pub fn rect(&self, tr: i32) -> [f32; 4] {
        let size = self.rect_size(tr);
        let pivot = self.tr(tr).ok().and_then(|t| t.rect.as_ref().map(|r| r.pivot)).unwrap_or(Vec2::splat(0.5));
        [-pivot.x * size.x, -pivot.y * size.y, size.x, size.y]
    }

    /// The parent-space point the anchors and pivot of a child rect refer to.
    fn anchor_reference(&self, tr: i32) -> Option<Vec2> {
        let t = self.tr(tr).ok()?;
        let r = t.rect.as_ref()?;
        let p = t.parent?;
        self.tr(p).ok()?.rect.as_ref()?;
        let pr = self.rect(p);
        let anchor = r.anchor_min + (r.anchor_max - r.anchor_min) * r.pivot;
        Some(Vec2::new(pr[0] + pr[2] * anchor.x, pr[1] + pr[3] * anchor.y))
    }

    /// Local position; a child RectTransform's x/y follow its anchors.
    pub fn local_position(&self, tr: i32) -> R<Vec3> {
        let t = self.tr(tr)?;
        if let (Some(r), Some(reference)) = (&t.rect, self.anchor_reference(tr)) {
            let xy = reference + r.anchored_position;
            return Ok(Vec3::new(xy.x, xy.y, t.position.z));
        }
        Ok(t.position)
    }

    pub fn set_local_position(&mut self, tr: i32, p: Vec3) -> R<()> {
        let reference = self.anchor_reference(tr);
        let t = self.tr_mut(tr)?;
        match (&mut t.rect, reference) {
            (Some(r), Some(reference)) => {
                r.anchored_position = Vec2::new(p.x, p.y) - reference;
                t.position.z = p.z;
            }
            _ => t.position = p,
        }
        self.mark_changed(tr);
        Ok(())
    }

    /// Local matrix of a transform (TRS).
    pub fn local_matrix(&self, tr: i32) -> R<Mat4> {
        let t = self.tr(tr)?;
        Ok(Mat4::from_scale_rotation_translation(t.scale, t.rotation, self.local_position(tr)?))
    }
    pub fn world_matrix(&self, tr: i32) -> R<Mat4> {
        // Walk up to the nearest memoized ancestor, then compose downwards.
        if let Some(&m) = self.derived().world.get(&tr) {
            return Ok(m);
        }
        let mut chain = vec![tr];
        let mut base = Mat4::IDENTITY;
        let mut parent = self.tr(tr)?.parent;
        while let Some(p) = parent {
            if chain.len() > 4096 {
                return Err(host("cyclic transform hierarchy"));
            }
            if let Some(&m) = self.derived().world.get(&p) {
                base = m;
                break;
            }
            chain.push(p);
            parent = self.tr(p)?.parent;
        }
        for &t in chain.iter().rev() {
            base *= self.local_matrix(t)?;
            self.derived().world.insert(t, base);
        }
        Ok(base)
    }
    pub fn world_rotation(&self, tr: i32) -> R<Quat> {
        let mut q = self.tr(tr)?.rotation;
        let mut parent = self.tr(tr)?.parent;
        while let Some(p) = parent {
            q = self.tr(p)?.rotation * q;
            parent = self.tr(p)?.parent;
        }
        Ok(q)
    }
    pub fn world_position(&self, tr: i32) -> R<Vec3> {
        Ok(self.world_matrix(tr)?.w_axis.truncate())
    }
    pub fn parent_matrix(&self, tr: i32) -> R<Mat4> {
        match self.tr(tr)?.parent {
            Some(p) => self.world_matrix(p),
            None => Ok(Mat4::IDENTITY),
        }
    }
    pub fn lossy_scale(&self, tr: i32) -> R<Vec3> {
        let mut s = self.tr(tr)?.scale;
        let mut parent = self.tr(tr)?.parent;
        while let Some(p) = parent {
            s *= self.tr(p)?.scale;
            parent = self.tr(p)?.parent;
        }
        Ok(s)
    }
    pub fn mark_changed(&mut self, tr: i32) {
        let mut pending = vec![tr];
        while let Some(t) = pending.pop() {
            if let Ok(data) = self.tr_mut(t) {
                data.has_changed = true;
                pending.extend(data.children.iter().copied());
            }
        }
    }

    pub fn set_world_position(&mut self, tr: i32, p: Vec3) -> R<()> {
        let local = self.parent_matrix(tr)?.inverse().transform_point3(p);
        self.set_local_position(tr, local)
    }
    pub fn set_world_rotation(&mut self, tr: i32, q: Quat) -> R<()> {
        let parent = match self.tr(tr)?.parent {
            Some(p) => self.world_rotation(p)?,
            None => Quat::IDENTITY,
        };
        self.tr_mut(tr)?.rotation = (parent.inverse() * q).normalize();
        self.mark_changed(tr);
        Ok(())
    }

    /// Reparent, keeping world placement when requested.
    pub fn set_parent(&mut self, tr: i32, parent: Option<i32>, world_stays: bool) -> R<()> {
        if parent == self.tr(tr)?.parent {
            return Ok(());
        }
        if let Some(p) = parent {
            let mut cursor = Some(p);
            while let Some(c) = cursor {
                if c == tr {
                    return Err(host("cannot parent a transform to its descendant"));
                }
                cursor = self.tr(c)?.parent;
            }
        }
        let (world, rotation, lossy) = if world_stays {
            (
                Some(self.world_position(tr)?),
                Some(self.world_rotation(tr)?),
                Some(self.lossy_scale(tr)?),
            )
        } else {
            (None, None, None)
        };
        let go = self.tr(tr)?.go;
        match self.tr(tr)?.parent {
            Some(old) => self.tr_mut(old)?.children.retain(|&c| c != tr),
            None => {
                let scene = self.go(go)?.scene;
                if let Some(roots) = self.roots_mut(scene) {
                    roots.retain(|&r| r != go);
                }
            }
        }
        self.tr_mut(tr)?.parent = parent;
        match parent {
            Some(p) => {
                self.tr_mut(p)?.children.push(tr);
                let scene = self.go(self.tr(p)?.go)?.scene;
                self.set_scene_recursive(go, scene)?;
            }
            None => {
                let scene = self.go(go)?.scene;
                if let Some(roots) = self.roots_mut(scene) {
                    roots.push(go);
                }
            }
        }
        if let (Some(w), Some(r), Some(s)) = (world, rotation, lossy) {
            self.set_world_position(tr, w)?;
            self.set_world_rotation(tr, r)?;
            let parent_scale = match parent {
                Some(p) => self.lossy_scale(p)?,
                None => Vec3::ONE,
            };
            let safe = |v: f32| if v.abs() < 1e-12 { 1.0 } else { v };
            self.tr_mut(tr)?.scale = Vec3::new(
                s.x / safe(parent_scale.x),
                s.y / safe(parent_scale.y),
                s.z / safe(parent_scale.z),
            );
        }
        self.mark_changed(tr);
        Ok(())
    }

    pub fn set_scene_recursive(&mut self, go: i32, scene: i32) -> R<()> {
        let mut pending = vec![go];
        while let Some(g) = pending.pop() {
            self.go_mut(g)?.scene = scene;
            let tr = self.transform_of(g)?;
            for &c in &self.tr(tr)?.children.clone() {
                pending.push(self.tr(c)?.go);
            }
        }
        Ok(())
    }

    /// GameObject and its descendants, depth first, parents first.
    pub fn hierarchy(&self, go: i32) -> Vec<i32> {
        let mut out = Vec::new();
        let mut pending = vec![go];
        while let Some(g) = pending.pop() {
            out.push(g);
            if let Ok(tr) = self.transform_of(g)
                && let Ok(t) = self.tr(tr)
            {
                for &c in t.children.iter().rev() {
                    if let Ok(child) = self.tr(c) {
                        pending.push(child.go);
                    }
                }
            }
        }
        out
    }

    pub fn path(&self, go: i32) -> String {
        let mut parts = Vec::new();
        let mut current = Some(go);
        while let Some(g) = current {
            parts.push(self.objects.get(&g).map(|o| o.name.clone()).unwrap_or_default());
            current = self
                .transform_of(g)
                .ok()
                .and_then(|t| self.tr(t).ok()?.parent)
                .and_then(|p| self.tr(p).ok().map(|p| p.go));
        }
        parts.reverse();
        parts.join("/")
    }

    /// `Transform.Find`: a relative path of child names.
    pub fn find_child(&self, tr: i32, path: &str) -> Option<i32> {
        let mut current = tr;
        for part in path.split('/') {
            if part.is_empty() {
                continue;
            }
            if part == ".." {
                current = self.tr(current).ok()?.parent?;
                continue;
            }
            current = *self.tr(current).ok()?.children.iter().find(|&&c| {
                self.tr(c)
                    .ok()
                    .and_then(|t| self.objects.get(&t.go))
                    .is_some_and(|o| o.name == part)
            })?;
        }
        Some(current)
    }

    /// Remove an object from the registry. The wrapper reads as destroyed.
    pub fn forget(&mut self, vm: &mut Runtime, id: i32) -> R<Option<Obj>> {
        self.revision += 1;
        self.membership += 1;
        let Some(obj) = self.objects.remove(&id) else { return Ok(None) };
        if matches!(&obj.kind, Kind::Component(_)) {
            self.component_classes.take();
        }
        self.pending_starts.remove(&id);
        self.rigidbodies.remove(&id);
        self.physics_colliders.remove(&id);
        self.physics_2d.remove(&id);
        self.by_wrapper.remove(&obj.wrapper.object());
        let _ = vm.set_field(obj.wrapper.object(), "m_CachedPtr", Value::NativeInt(0));
        Ok(Some(obj))
    }
}

pub(crate) fn destroyed() -> Error {
    Error::Managed {
        type_name: "UnityEngine.MissingReferenceException".into(),
        message: "The object of type has been destroyed but you are still trying to access it.".into(),
        stack_trace: Vec::new(),
    }
}

pub(crate) fn null_reference() -> Error {
    Error::Managed {
        type_name: "System.NullReferenceException".into(),
        message: "Object reference not set to an instance of an object".into(),
        stack_trace: Vec::new(),
    }
}
