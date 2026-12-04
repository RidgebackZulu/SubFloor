//! SubFloor's RSP support: the SDRplay API 3.15, loaded at run time.

pub mod api;
mod device;
pub mod ffi;
pub mod model;
mod probe;

pub use probe::probe;

pub use device::{Rsp, RspConfig, RspInfo, RspState, RspStatus};
pub use model::Model;
