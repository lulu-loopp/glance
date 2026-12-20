// Read by build.rs too (`include!`), which has it link each of these to be loaded when first called: no more than
// plain Rust here.

/// The libraries of Windows that Glance calls into and that not every Windows has: the Host Compute Service's (there
/// only with the virtual machine platform turned on), Media Foundation's two (not on the N editions without their media
/// pack), the wireless one's (not on a Windows without wireless), DXCore's (not before Windows 10's May 2019
/// update), ICU's calendars (time zones by name: not before Windows 10's Creators Update) and Windows Search's
/// (its filters loaded for a file: not on a Windows with Windows Search taken out). Each is loaded when first called, so Glance starts
/// on a Windows without it, and is called only where `present` finds it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Optional {
    HostCompute,
    MediaPlatform,
    MediaReadWrite,
    Wireless,
    DxCore,
    Icu,
    Search,
}

impl Optional {
    pub const ALL: [Optional; 7] = [Optional::HostCompute, Optional::MediaPlatform, Optional::MediaReadWrite, Optional::Wireless, Optional::DxCore, Optional::Icu, Optional::Search];

    /// The library's file, in System32.
    pub const fn file(self) -> &'static str {
        match self {
            Optional::HostCompute => "computecore.dll",
            Optional::MediaPlatform => "mfplat.dll",
            Optional::MediaReadWrite => "mfreadwrite.dll",
            Optional::Wireless => "wlanapi.dll",
            Optional::DxCore => "dxcore.dll",
            Optional::Icu => "icuin.dll",
            Optional::Search => "query.dll",
        }
    }
}
