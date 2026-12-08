//! The apps' color scheme, as Settings > Personalization > Colors sets it: the value the window's
//! Match system follows, so drawings and the window agree.

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;

use crate::platform::Scheme;

impl Scheme for super::Windows {
    /// Light unless apps are set dark, as Windows draws a system with no setting.
    fn system_dark() -> bool {
        let mut light: u32 = 1;
        let mut size = u32::try_from(size_of::<u32>()).expect("a DWORD's size fits");
        // SAFETY: `light` is a live, writable DWORD and `size` holds its size, as a REG_DWORD read
        // requires; the key and value names are static wide strings.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut light).cast()),
                Some(&raw mut size),
            )
        };
        read.is_ok() && light == 0
    }
}
