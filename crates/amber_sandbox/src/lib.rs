//! Amber capability sandbox and virtual filesystem (VFS)

pub mod landlock;
pub mod permissions;
pub mod virtual_fs;

pub use landlock::{
    apply as apply_landlock, probe_abi as probe_landlock_abi, LandlockError, LandlockFsAccess,
    LandlockNetPolicy, LandlockPathRule, LandlockPolicy, LandlockStatus, LANDLOCK_NET_MIN_ABI,
};
pub use permissions::*;
pub use virtual_fs::*;
