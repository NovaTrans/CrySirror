// SPDX-License-Identifier: MPL-2.0
use super::*;

impl Metadata<'_> {
    pub(crate) fn owner_methods(&self, owner: u32) -> Result<Range<usize>> {
        let ty = self
            .types
            .get(owner as usize)
            .context("invalid delegate owner")?;
        row_range(u32_at(ty, 36), u16_at(ty, 64).into(), self.methods.len())
    }

    pub(crate) fn owner_fields(&self, owner: u32) -> Result<impl Iterator<Item = (u32, u32)> + '_> {
        let ty = self
            .types
            .get(owner as usize)
            .context("invalid static field owner")?;
        let range = row_range(u32_at(ty, 32), u16_at(ty, 68).into(), self.fields.len())?;
        Ok(range.map(|i| (u32_at(&self.fields[i], 4), u32_at(&self.fields[i], 8))))
    }

    pub(crate) fn object_flags(&self, owner: u32) -> Result<(u32, u32)> {
        let ty = self
            .types
            .get(owner as usize)
            .context("invalid allocation owner")?;
        Ok((u32_at(ty, 28), u32_at(ty, 80)))
    }

    pub(crate) fn parent_type(&self, row: u32) -> Result<u32> {
        let ty = self
            .types
            .get(row as usize)
            .context("invalid delegate class")?;
        Ok(u32_at(ty, 16))
    }

    pub(crate) fn named_type(&self, image: &str, namespace: &str, name: &str) -> Result<u32> {
        Ok(self.top_level_type(image, namespace, name)?.try_into()?)
    }
}

impl Metadata<'_> {
    pub(crate) fn attributes_v27(&self, image_name: &str, token: u32) -> Result<Vec<u32>> {
        ensure!(self.version == 27, "unsupported IL2CPP attribute encoding");
        let image = self
            .images
            .iter()
            .find(|i| self.string(u32_at(*i, 0)).ok() == Some(image_name))
            .context("missing attribute owner image")?;
        let rows = rows::<12>(self.attribute_directory)?;
        let types = super::rows::<4>(self.attribute_types)?;
        let range = row_range(u32_at(image, 32), u32_at(image, 36), rows.len())?;
        let mut matches = rows[range].iter().filter(|r| u32_at(*r, 0) == token);
        let Some(entry) = matches.next() else {
            return Ok(Vec::new());
        };
        ensure!(
            matches.next().is_none(),
            "duplicate custom attribute record"
        );
        let range = row_range(u32_at(entry, 4), u32_at(entry, 8), types.len())?;
        Ok(types[range]
            .iter()
            .map(|row| u32::from_le_bytes(*row))
            .collect())
    }
}

impl Metadata<'_> {
    pub(crate) fn image_types_for_burst(&self, image: &str, owner: u32) -> Result<bool> {
        Ok(self.image_types(image)?.contains(&(owner as usize)))
    }
}

impl Metadata<'_> {
    pub(crate) fn string_literal(&self, index: u32) -> Result<&str> {
        let table = rows::<8>(self.literals)?;
        let row = table
            .get(index as usize)
            .context("invalid string literal index")?;
        let range = row_range(u32_at(row, 4), u32_at(row, 0), self.literal_bytes.len())?;
        Ok(std::str::from_utf8(&self.literal_bytes[range])?)
    }
}

impl Metadata<'_> {
    pub(crate) fn runtime_class_token(&self, owner: u32) -> Result<u32> {
        let row = self
            .types
            .get(owner as usize)
            .context("invalid RGCTX type owner")?;
        let token = u32_at(row, 84);
        ensure!(
            token >> 24 == 2 && token & 0x00ff_ffff != 0,
            "invalid RGCTX TypeDef token"
        );
        Ok(token)
    }
    pub(crate) fn sole_generic_parameter(&self, owner: u32, method: bool) -> Result<u32> {
        let range=self.generic_parameter_range(owner,method)?;
        ensure!(range.len()==1,"expected a single generic parameter");
        Ok(range.start as u32)
    }

    pub(crate) fn generic_parameter_range(&self,owner:u32,method:bool)->Result<Range<usize>>{
        let idx = if method {
            ensure!(
                (owner as usize) < self.methods.len(),
                "invalid generic method owner"
            );
            u32_at(self.methods.row(owner as usize).parameters_and_flags, 4)
        } else {
            u32_at(
                self.types
                    .get(owner as usize)
                    .context("invalid generic class owner")?,
                24,
            )
        };
        let arity=self.generic_arity(idx,owner,method)?;
        ensure!(arity>0,"missing generic parameters");
        row_range(u32_at(&self.generic_containers[idx as usize],12),u32::try_from(arity)?,self.generic_parameters.len())
    }
}
