// SPDX-License-Identifier: MPL-2.0
use crysirror_core::{
    Error, Result,
    path::{Mount, VfsPath},
    service::{AssetReader, ClientStorage, StorageMetadata},
};
use crysirror_win32::files::Files;
use std::sync::Arc;

struct SparseDisk;
const SIZE: u64 = (1 << 34) + u32::MAX as u64;
impl AssetReader for SparseDisk {
    fn len(&self) -> Result<u64> {
        Ok(SIZE)
    }
    fn read_at(&self, offset: u64, dst: &mut [u8]) -> Result<usize> {
        // Force partial provider reads to exercise the stream loop.
        let n = SIZE.saturating_sub(offset).min(dst.len().min(17) as u64) as usize;
        for (i, p) in dst[..n].iter_mut().enumerate() {
            *p = (offset + i as u64) as u8;
        }
        Ok(n)
    }
}
impl ClientStorage for SparseDisk {
    fn metadata(&self, mount: Mount, name: &str) -> Result<Option<StorageMetadata>> {
        Ok(
            (mount == Mount::Asset && name == "Huge.bin").then_some(StorageMetadata {
                is_directory: false,
                size: Some(SIZE),
                created_ms: None,
                modified_ms: None,
                accessed_ms: None,
            }),
        )
    }
    fn open_read(&self, path: &VfsPath) -> Result<Arc<dyn AssetReader>> {
        if path.relative() == "Huge.bin" && path.mount() == Mount::Asset {
            Ok(Arc::new(Self))
        } else {
            Err(Error::NotFound)
        }
    }
    fn read(&self, _: &VfsPath) -> Result<Vec<u8>> {
        panic!("whole asset read")
    }
    fn write_atomic(&self, path: &VfsPath, _: &[u8]) -> Result<()> {
        assert_eq!(path.mount(), Mount::Save);
        Err(Error::ReadOnly)
    }
    fn remove(&self, _: &VfsPath) -> Result<()> {
        panic!("unexpected remove")
    }
    fn list(&self, mount: Mount, _: &str) -> Result<Vec<String>> {
        Ok(if mount == Mount::Asset {
            vec!["Huge.bin".into()]
        } else {
            vec![]
        })
    }
}

#[test]
fn sparse_64bit_source_short_reads_and_failed_save_transaction() {
    let mut f = Files::default();
    let h = f.open_existing(&SparseDisk, "huge.bin", 0x42).unwrap();
    assert_eq!(f.size(h), Ok(SIZE));
    assert_eq!(f.seek(h, -19, 2), Ok(SIZE - 19));
    let mut bytes = Vec::new();
    assert_eq!(
        f.read(h, u32::MAX, |_, s| {
            bytes.extend_from_slice(s);
            Ok(())
        }),
        Ok(19)
    );
    assert_eq!(
        bytes,
        (SIZE - 19..SIZE).map(|i| i as u8).collect::<Vec<_>>()
    );
    f.seek(h, 0, 0).unwrap();
    let other = f.open_existing(&SparseDisk, "Huge.bin", 0x40).unwrap();
    assert_eq!(f.seek(h, 44, 0), Ok(44));
    assert_eq!(f.set_end(&SparseDisk, h), Err(29));
    assert_eq!(f.size(other), Ok(SIZE));
    assert_eq!(f.write_positioned(&SparseDisk, h, Some(768), 8, |_| panic!("over budget")), Err(112));
    assert_eq!(f.seek(h, 0, 1), Ok(44));
    assert_eq!(f.seek(h, 0, 1), Ok(44));
    assert_eq!(f.read(h, 4096, |_, _| Err(998)), Err(998));
    assert_eq!(f.seek(h, 0, 1), Ok(44));
    assert_eq!(f.seek(other, 0, 1), Ok(0));
    f.close(h).unwrap();
    f.close(other).unwrap();
}

#[test]
fn full_path_retains_wide_units_and_never_acquires_a_guest_volume() {
    let f = Files::default();
    let name = [0xd800, 0x5c, 0x8868, 0xdc00];
    let result = f.full_path(&name).unwrap();
    assert_eq!(result.words, [67, 58, 92, 0xd800, 92, 0x8868, 0xdc00]);
    assert_eq!(result.file_part, Some(5));
    for (input, expected, part) in [
        ("D:child", "D:\\child", Some(3)),
        ("\\\\server\\share\\..\\file", "\\\\server\\share\\file", Some(15)),
        ("../../name", "C:\\name", Some(3)),
        ("c:/folder/nul.txt", "\\\\.\\nul", None),
    ] {
        let path = f.full_path(&input.encode_utf16().collect::<Vec<_>>()).unwrap();
        assert_eq!(String::from_utf16(&path.words).unwrap(), expected);
        assert_eq!(path.file_part, part);
    }
    assert_eq!(f.disk_name("D:child").unwrap_err(), 15);
    assert_eq!(f.disk_name("\\\\host\\share\\child").unwrap_err(), 53);
    assert_eq!(f.disk_name("c:/folder/nul.txt").unwrap_err(), 53);
    assert_eq!(f.disk_name("C:/a*b").unwrap_err(), 123);
    assert!(f.full_path(&vec![65; 32767]).is_err());
}

#[test]
fn current_directory_is_per_guest_and_failed_changes_preserve_it() {
    let mut f = Files::default();
    assert_eq!(f.change_directory(&SparseDisk, "C:/windows"), Ok(()));
    assert_eq!(f.change_directory(&SparseDisk, "missing"), Err(2));
    assert_eq!(f.change_directory(&SparseDisk, "C:/Huge.bin"), Err(267));
    assert_eq!(f.current_directory(), "C:\\windows");
    assert_eq!(f.disk_name("child.txt").unwrap().relative(), "windows/child.txt");
    assert_eq!(f.disk_name("../Huge.bin").unwrap().relative(), "Huge.bin");
    assert_eq!(Files::default().current_directory(), "C:\\");
}
