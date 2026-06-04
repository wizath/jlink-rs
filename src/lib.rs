#[cfg(feature = "tokio")]
pub mod async_jlink;

pub mod jlink;

#[cfg(feature = "tokio")]
pub use async_jlink::AsyncJLink;

pub use jlink::{
    default_library_candidates, ConnectSpeed, FlashProgress, JLink, JLinkConnectInfo,
    JLinkDeviceInfo, JLinkHost, JLinkMemoryArea, JlinkError, JlinkErrorDomain, JlinkResult,
    OpenOptions, RttCommand, TargetInterface,
};
