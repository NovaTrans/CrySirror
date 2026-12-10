// SPDX-License-Identifier: MPL-2.0
//! Live2D Cubism models as engine puppets (ADR 0029): the model files are
//! parsed and evaluated here (no vendor core is loaded), and a model is a
//! [`crysirror_puppet::PuppetSource`] whose frames the shared renderer draws.
#![forbid(unsafe_code)]
pub mod cubism2;
pub mod cubism4;
pub mod effects;
pub mod frame;
pub mod framework;
pub mod framework2;
pub mod moc2;
pub mod moc3;
pub mod motion;
pub mod physics;
pub mod puppet;
pub mod user_model;
pub mod user_model2;
