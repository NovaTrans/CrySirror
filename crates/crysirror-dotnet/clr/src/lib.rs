//! Independent managed-code execution in Rust. See COMPATIBILITY.md for the
//! tested boundary; this crate is not a drop-in replacement for Unity's Mono.
pub mod compatibility;
pub mod deployment;
pub mod error;
pub mod fast_hash;
pub mod ffi;
pub mod heap;
pub mod jit;
pub mod metadata;
pub mod legacy_policy;
pub mod platform;
pub mod resource_limits;
pub mod runtime;
pub mod unity;
pub mod value;
pub use error::{Error, Result};
pub use metadata::Assembly;
pub use metadata::strong_name::{StrongNamePolicy, StrongNameReport, StrongNameStatus};
pub use platform::{Endianness, HostPlatform};
pub use resource_limits::{HeapResourceLimits, HeapResourceUsage, ResourceLimits, ResourceUsage};
pub use runtime::{
    BigIntegerFloatMode, FinalizerMode, LinqIntegerSumMode, Runtime, RuntimeConfig, SharedRuntime,
};
pub use value::{Elements, MethodHandle, ObjectRef, PackedLayout, TypeHandle, Value};
