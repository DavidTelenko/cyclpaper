//! `cycl-ipc`: shared wire/RPC protocol, AF_UNIX socket transport, and reusable daemon engine.
//!
//! Keeps compositor/OS windowing specifics strictly out of the protocol and CLI layers: platform
//! hosts (such as `cyclpaper-wayland`, `cyclpaper-kde`, and `cyclpaper-windows`) implement or wrap
//! [`WallpaperHost`] / [`DaemonEngine`] and serve requests accepted by [`IpcListener`].

pub mod daemon;
pub mod platform;
pub mod plugin;
pub mod protocol;
pub mod transport;

pub use daemon::{
    DaemonConfig, DaemonEngine, WallpaperHost, local_clock_now, parse_clock_or_iso8601,
};
pub use platform::{
    configure_detached_daemon, default_host_binary, is_executable_file, plugin_filename_suffix,
};
pub use plugin::{
    ENV_JSON, ENV_QUIET, ENV_SOCKET, ENV_VERBOSE, PLUGIN_META_FLAG, PLUGIN_PATH_ENV, PluginMeta,
    SHOW_ALL_PLUGINS_ENV,
};
pub use protocol::{
    ApplyRequest, ClockTickRequest, NextSchedule, OverrideState, PROTOCOL_VERSION, ReloadRequest,
    Request, RequestEnvelope, Response, ResponseEnvelope, SetRequest, StatusSnapshot,
};
pub use transport::{
    DEFAULT_TIMEOUT, IpcError, IpcListener, default_config_path, default_socket_path, send,
    send_with_timeout, socket_exists,
};
