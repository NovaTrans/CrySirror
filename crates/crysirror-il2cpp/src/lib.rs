// SPDX-License-Identifier: MPL-2.0
//! IL2CPP metadata and runtime-loaded Windows i386 and AMD64 method translation.
#![forbid(unsafe_code)]
pub mod metadata;
pub use metadata::Metadata;

#[cfg(feature = "runtime")]
use unity_clr as clr;
#[cfg(feature = "runtime")]
pub mod class_layout;
#[cfg(feature = "runtime")]
pub mod code;
#[cfg(feature = "runtime")]
pub mod domain;
#[cfg(feature = "runtime")]
pub mod native_image;
#[cfg(feature = "runtime")]
mod native_component;
#[cfg(feature = "runtime")]
pub mod runtime_metadata;
#[cfg(feature = "runtime")]
pub mod types;
#[cfg(feature = "runtime")]
pub use domain::LoadedModule;
#[cfg(feature = "runtime")]
pub use runtime_metadata::{ResolvedUsage, RuntimeMetadata, UsageIdentity};

#[cfg(feature = "runtime")]
pub mod burst_delegate;

#[cfg(feature = "runtime")]
pub(crate) mod burst_direct;

#[cfg(feature = "runtime")]
pub mod unity_objects;

#[cfg(feature = "runtime")]
mod xr_system;

#[cfg(all(test, feature = "runtime"))]
mod class_field_tests;
#[cfg(feature = "runtime")]
mod class_init;
#[cfg(feature = "runtime")]
mod class_statics;

#[cfg(feature = "runtime")]
mod object_new;
#[cfg(feature = "runtime")]
mod managed_objects;

#[cfg(feature="runtime")]
mod array_empty;

#[cfg(feature = "runtime")]
mod vector_code;

#[cfg(feature = "runtime")]
mod time_interval;
