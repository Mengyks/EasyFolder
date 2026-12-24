//! Core state, persistence and domain services.
//! Phase 1 (real-folder repositioning): model/config/store/meta/folders/
//! references/icons/launch/validate/migration/legacy/events/errors.

pub mod config;
pub mod errors;
pub mod events;
pub mod folder_icon;
pub mod folders;
pub mod icons;
pub mod launch;
pub mod legacy;
pub mod meta;
pub mod migration;
pub mod model;
pub mod references;
pub mod store;
#[cfg(test)]
pub mod test_support;
pub mod validate;
