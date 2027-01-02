#[cfg(target_os = "macos")]
use std::path::{Path, PathBuf};

use super::Status;

fn status_from_raw(raw: isize) -> Result<Status, String> {
    match raw {
        0 => Ok(Status::Off),
        1 => Ok(Status::On),
        2 => Ok(Status::ApprovalRequired),
        3 => Ok(Status::Unavailable(
            "系统未找到登录启动服务，请从已安装的 AnyPic.app 运行".to_owned(),
        )),
        _ => Err(format!("无法识别系统启动状态（{raw}）")),
    }
}

/// Only stable installed bundles are eligible. Never register a DMG, translocated app, raw
/// development executable, or a temporary QA bundle as a durable login item.
#[cfg(target_os = "macos")]
fn installed_bundle(
    executable: &Path,
    user_applications: Option<&Path>,
) -> Result<PathBuf, String> {
    let install_error = || "请将 AnyPic.app 放入「应用程序」后开启开机启动".to_owned();
    let macos = executable.parent().ok_or_else(install_error)?;
    let contents = macos.parent().ok_or_else(install_error)?;
    let bundle = contents.parent().ok_or_else(install_error)?;
    if !executable.is_absolute()
        || executable.file_name() != Some(std::ffi::OsStr::new("anypic"))
        || macos.file_name() != Some(std::ffi::OsStr::new("MacOS"))
        || contents.file_name() != Some(std::ffi::OsStr::new("Contents"))
        || bundle.extension() != Some(std::ffi::OsStr::new("app"))
        || executable
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation")
        || !(bundle.starts_with("/Applications")
            || user_applications.is_some_and(|directory| bundle.starts_with(directory)))
    {
        return Err(install_error());
    }
    Ok(bundle.to_path_buf())
}

fn check_identity(actual: &str, expected: &str) -> Result<(), String> {
    if actual == expected {
        Ok(())
    } else {
        Err("当前应用包身份不匹配，不能修改登录启动项".to_owned())
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use crate::startup::Backend;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject};
    use std::ffi::{CStr, c_char};

    #[link(name = "ServiceManagement", kind = "framework")]
    unsafe extern "C" {}

    pub struct SystemBackend {
        executable: Result<PathBuf, String>,
        user_applications: Option<PathBuf>,
        app_id: String,
    }

    impl SystemBackend {
        pub fn new(app_id: &str) -> Self {
            Self {
                executable: std::env::current_exe()
                    .map_err(|error| format!("无法确认应用位置：{error}")),
                user_applications: std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join("Applications")),
                app_id: app_id.to_owned(),
            }
        }

        fn with_service<T>(
            &self,
            run: impl FnOnce(&AnyObject) -> Result<T, String>,
        ) -> Result<T, String> {
            let executable = self.executable.as_ref().map_err(Clone::clone)?;
            installed_bundle(executable, self.user_applications.as_deref())?;
            autoreleasepool(|_| {
                let bundle_class = AnyClass::get(c"NSBundle").ok_or("无法读取当前应用包")?;
                // SAFETY: Foundation's NSBundle class methods and returned objects have the
                // documented signatures; retained objects stay alive throughout this pool.
                let bundle: Option<Retained<AnyObject>> =
                    unsafe { objc2::msg_send![bundle_class, mainBundle] };
                let bundle = bundle.ok_or("无法读取当前应用包")?;
                let identifier: Option<Retained<AnyObject>> =
                    unsafe { objc2::msg_send![&*bundle, bundleIdentifier] };
                let identifier = identifier.ok_or("当前不是已安装的应用包")?;
                check_identity(&ns_string(&identifier)?, &self.app_id)?;
                let class =
                    AnyClass::get(c"SMAppService").ok_or("开机启动需要 macOS 13 或更新版本")?;
                let service: Option<Retained<AnyObject>> =
                    unsafe { objc2::msg_send![class, mainAppService] };
                let service = service.ok_or("系统未找到主应用登录启动服务")?;
                run(&service)
            })
        }
    }

    fn ns_string(string: &AnyObject) -> Result<String, String> {
        // SAFETY: callers supply NSString instances. UTF8String is NUL-terminated and remains
        // valid while the retained NSString and its enclosing autorelease pool remain alive.
        let raw: *const c_char = unsafe { objc2::msg_send![string, UTF8String] };
        if raw.is_null() {
            return Err("系统返回了无效文字".to_owned());
        }
        unsafe { CStr::from_ptr(raw) }
            .to_str()
            .map(str::to_owned)
            .map_err(|_| "系统文字不是有效 UTF-8".to_owned())
    }

    fn error_message(error: Option<Retained<AnyObject>>) -> String {
        let Some(error) = error else {
            return "系统未接受启动项变更".to_owned();
        };
        // SAFETY: register/unregister's NSError out parameter is retained by objc2 and is a
        // documented NSError instance. Nothing is moved out of the worker's autorelease pool.
        let code: isize = unsafe { objc2::msg_send![&*error, code] };
        let description: Option<Retained<AnyObject>> =
            unsafe { objc2::msg_send![&*error, localizedDescription] };
        let description = description
            .and_then(|text| ns_string(&text).ok())
            .unwrap_or_else(|| "系统未接受启动项变更".to_owned());
        format!("{description}（系统错误 {code}）")
    }

    impl Backend for SystemBackend {
        fn read(&self) -> Result<Status, String> {
            self.with_service(|service| {
                // SAFETY: SMAppService.status returns the SDK's NSInteger-backed enum.
                let raw: isize = unsafe { objc2::msg_send![service, status] };
                status_from_raw(raw)
            })
            .or_else(|reason| Ok(Status::Unavailable(reason)))
        }

        fn set_enabled(&self, enabled: bool) -> Result<(), String> {
            self.with_service(|service| {
                let raw: isize = unsafe { objc2::msg_send![service, status] };
                match (status_from_raw(raw)?, enabled) {
                    (Status::On, true) | (Status::Off, false) => return Ok(()),
                    (Status::ApprovalRequired, true) => {
                        return Err("已经登记，但系统尚未允许；不会自动重新登记".to_owned());
                    }
                    (Status::Unavailable(reason), _) => return Err(reason),
                    _ => {}
                }
                let mut error: Option<Retained<AnyObject>> = None;
                // SAFETY: these documented methods return Objective-C BOOL and take an
                // autoreleasing NSError**. objc2 converts bool and retains the out parameter.
                // mainAppService affects future logins, not a helper or another running app.
                let success: bool = unsafe {
                    if enabled {
                        objc2::msg_send![service, registerAndReturnError: &mut error]
                    } else {
                        objc2::msg_send![service, unregisterAndReturnError: &mut error]
                    }
                };
                if success {
                    Ok(())
                } else {
                    Err(error_message(error))
                }
            })
        }
    }
}

#[cfg(target_os = "macos")]
pub use native::SystemBackend;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_macos_statuses_distinguish_enabled_approval_and_unknown() {
        assert_eq!(status_from_raw(0), Ok(Status::Off));
        assert_eq!(status_from_raw(1), Ok(Status::On));
        assert_eq!(status_from_raw(2), Ok(Status::ApprovalRequired));
        assert!(matches!(status_from_raw(3), Ok(Status::Unavailable(_))));
        assert!(status_from_raw(99).is_err());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn startup_macos_accepts_only_stable_installed_application_bundles() {
        assert_eq!(
            installed_bundle(
                Path::new("/Applications/AnyPic.app/Contents/MacOS/anypic"),
                None
            )
            .unwrap(),
            Path::new("/Applications/AnyPic.app")
        );
        assert!(
            installed_bundle(
                Path::new("/Users/example/Applications/AnyPic Beta.app/Contents/MacOS/anypic"),
                Some(Path::new("/Users/example/Applications"))
            )
            .is_ok()
        );
        for path in [
            "/tmp/AnyPic.app/Contents/MacOS/anypic",
            "/Volumes/AnyPic/AnyPic.app/Contents/MacOS/anypic",
            "/ApplicationsOther/AnyPic.app/Contents/MacOS/anypic",
            "/Applications/AppTranslocation/AnyPic.app/Contents/MacOS/anypic",
            "/Applications/AnyPic.app/Contents/MacOS/other",
            "/work/target/release/anypic",
            "AnyPic.app/Contents/MacOS/anypic",
        ] {
            assert!(installed_bundle(Path::new(path), None).is_err(), "{path}");
        }
    }

    #[test]
    fn startup_macos_bundle_identity_must_match_the_running_application() {
        assert!(check_identity("com.anypic.desktop", "com.anypic.desktop").is_ok());
        assert!(check_identity("com.example.other", "com.anypic.desktop").is_err());
        assert!(check_identity("", "com.anypic.desktop").is_err());
    }
}
