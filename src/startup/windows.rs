use super::Status;

const VALUE_NAME: &str = "AnyPic";
const REG_SZ: u32 = 1;
const MAX_COMMAND_UNITS: usize = 260;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Value {
    kind: u32,
    data: Vec<u16>,
}

/// Produce one executable argument, not a shell command. The native Path is checked for
/// absoluteness before supplying its UTF-16; pure tests need no Windows or registry access.
fn executable_command(path: &[u16], absolute: bool) -> Result<Vec<u16>, String> {
    if !absolute
        || path.is_empty()
        || path
            .iter()
            .any(|unit| *unit == 0 || *unit == u16::from(b'"'))
    {
        return Err("启动路径必须是有效的绝对 EXE 路径".to_owned());
    }
    if String::from_utf16(path).is_err() {
        return Err("启动路径包含无效 UTF-16".to_owned());
    }
    if path.len() > MAX_COMMAND_UNITS - 2 {
        return Err("启动命令超过 Windows Run 的 260 字符限制，请使用较短的应用路径".to_owned());
    }
    let mut command = Vec::with_capacity(path.len() + 3);
    command.push(u16::from(b'"'));
    command.extend_from_slice(path);
    command.push(u16::from(b'"'));
    command.push(0);
    Ok(command)
}

fn byte_length(data: &[u16]) -> Result<u32, String> {
    data.len()
        .checked_mul(2)
        .and_then(|len| u32::try_from(len).ok())
        .ok_or_else(|| "启动项数据过长".to_owned())
}

fn registered_status(value: Option<Value>, command: &[u16]) -> Result<Status, String> {
    let Some(value) = value else {
        return Ok(Status::Off);
    };
    if value.kind != REG_SZ
        || value.data.is_empty()
        || value.data.len() > MAX_COMMAND_UNITS + 1
        || value.data.last() != Some(&0)
        || value.data[..value.data.len() - 1].contains(&0)
        || String::from_utf16(&value.data[..value.data.len() - 1]).is_err()
    {
        return Err("同名启动项内容异常，不会覆盖或删除".to_owned());
    }
    if value.data == command {
        Ok(Status::On)
    } else {
        Err("同名启动项指向其它位置，不会覆盖或删除".to_owned())
    }
}

trait Registry {
    fn read(&self) -> Result<Option<Value>, String>;
    fn write(&self, command: &[u16]) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
}

fn set_registration(
    registry: &impl Registry,
    command: &[u16],
    enabled: bool,
) -> Result<(), String> {
    // Re-read immediately before changing the fixed named value, not merely when UI opened.
    match (registered_status(registry.read()?, command)?, enabled) {
        (Status::Off, true) => registry.write(command),
        (Status::On, false) => registry.delete(),
        _ => Ok(()),
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use crate::startup::Backend;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };

    const RUN_KEY: *const u16 =
        windows_sys::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

    struct CurrentUserRun;

    fn value_name() -> Vec<u16> {
        VALUE_NAME
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }

    impl Registry for CurrentUserRun {
        fn read(&self) -> Result<Option<Value>, String> {
            let name = value_name();
            let mut buffer = [0u16; MAX_COMMAND_UNITS + 2];
            let mut bytes = byte_length(&buffer)?;
            let mut kind = 0;
            // SAFETY: fixed NUL-terminated key/name, bounded aligned UTF-16 out buffer and
            // valid out pointers. Only this user's one named value is read; no key is created.
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    RUN_KEY,
                    name.as_ptr(),
                    RRF_RT_REG_SZ,
                    &mut kind,
                    buffer.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
                return Ok(None);
            }
            if status != ERROR_SUCCESS {
                return Err(format!("读取当前用户启动项失败（Windows 错误 {status}）"));
            }
            let bytes = bytes as usize;
            if bytes == 0 || !bytes.is_multiple_of(2) || bytes > std::mem::size_of_val(&buffer) {
                return Err("系统返回了无效启动项长度".to_owned());
            }
            Ok(Some(Value {
                kind,
                data: buffer[..bytes / 2].to_vec(),
            }))
        }

        fn write(&self, command: &[u16]) -> Result<(), String> {
            let name = value_name();
            let bytes = byte_length(command)?;
            // SAFETY: command is a validated REG_SZ including its NUL, bytes includes it;
            // predefined HKCU needs no close. This creates only the required subkey/value.
            let status = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    RUN_KEY,
                    name.as_ptr(),
                    REG_SZ,
                    command.as_ptr().cast(),
                    bytes,
                )
            };
            if status == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!("保存当前用户启动项失败（Windows 错误 {status}）"))
            }
        }

        fn delete(&self) -> Result<(), String> {
            let name = value_name();
            // SAFETY: only the previously validated named value is removed; the Run key and
            // all other programs' values remain. No HKLM/elevation/StartupApproved changes.
            let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, name.as_ptr()) };
            if status == ERROR_SUCCESS
                || status == ERROR_FILE_NOT_FOUND
                || status == ERROR_PATH_NOT_FOUND
            {
                Ok(())
            } else {
                Err(format!("删除当前用户启动项失败（Windows 错误 {status}）"))
            }
        }
    }

    pub struct SystemBackend {
        command: Result<Vec<u16>, String>,
    }

    impl SystemBackend {
        pub fn new() -> Self {
            let command = std::env::current_exe()
                .map_err(|error| format!("无法确认应用位置：{error}"))
                .and_then(|path| {
                    executable_command(
                        &path.as_os_str().encode_wide().collect::<Vec<_>>(),
                        path.is_absolute(),
                    )
                });
            Self { command }
        }
    }

    impl Backend for SystemBackend {
        fn read(&self) -> Result<Status, String> {
            let command = match &self.command {
                Ok(command) => command,
                Err(reason) => return Ok(Status::Unavailable(reason.clone())),
            };
            registered_status(CurrentUserRun.read()?, command)
        }
        fn set_enabled(&self, enabled: bool) -> Result<(), String> {
            set_registration(
                &CurrentUserRun,
                self.command.as_ref().map_err(Clone::clone)?,
                enabled,
            )
        }
    }
}

#[cfg(windows)]
pub use native::SystemBackend;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    struct FakeRegistry {
        values: Mutex<BTreeMap<String, Value>>,
        error: Option<String>,
        writes: Mutex<usize>,
    }
    impl FakeRegistry {
        fn new() -> Self {
            Self {
                values: Mutex::new(BTreeMap::new()),
                error: None,
                writes: Mutex::new(0),
            }
        }
    }
    impl Registry for FakeRegistry {
        fn read(&self) -> Result<Option<Value>, String> {
            if let Some(error) = &self.error {
                return Err(error.clone());
            }
            Ok(self.values.lock().unwrap().get(VALUE_NAME).cloned())
        }
        fn write(&self, command: &[u16]) -> Result<(), String> {
            *self.writes.lock().unwrap() += 1;
            self.values.lock().unwrap().insert(
                VALUE_NAME.to_owned(),
                Value {
                    kind: REG_SZ,
                    data: command.to_vec(),
                },
            );
            Ok(())
        }
        fn delete(&self) -> Result<(), String> {
            *self.writes.lock().unwrap() += 1;
            self.values.lock().unwrap().remove(VALUE_NAME);
            Ok(())
        }
    }
    fn command(path: &str) -> Vec<u16> {
        executable_command(&path.encode_utf16().collect::<Vec<_>>(), true).unwrap()
    }

    #[test]
    fn startup_windows_quotes_spaces_unicode_and_counts_the_nul_in_bytes() {
        let data = command(r"C:\图片工具\Any Pic\AnyPic.exe");
        assert_eq!(
            String::from_utf16(&data[..data.len() - 1]).unwrap(),
            "\"C:\\图片工具\\Any Pic\\AnyPic.exe\""
        );
        assert_eq!(data.last(), Some(&0));
        assert_eq!(byte_length(&data).unwrap() as usize, data.len() * 2);
    }

    #[test]
    fn startup_windows_enforces_complete_command_length_and_valid_path_units() {
        assert_eq!(
            executable_command(&vec![u16::from(b'a'); 258], true)
                .unwrap()
                .len(),
            261
        );
        assert!(executable_command(&vec![u16::from(b'a'); 259], true).is_err());
        assert!(executable_command(&[], true).is_err());
        assert!(executable_command(&[0], true).is_err());
        assert!(executable_command(&[u16::from(b'"')], true).is_err());
        assert!(executable_command(&[0xd800], true).is_err());
        assert!(executable_command(&[u16::from(b'a')], false).is_err());
    }

    #[test]
    fn startup_windows_absent_and_matching_values_are_off_and_on() {
        let target = command(r"C:\Apps\AnyPic.exe");
        assert_eq!(registered_status(None, &target), Ok(Status::Off));
        assert_eq!(
            registered_status(
                Some(Value {
                    kind: REG_SZ,
                    data: target.clone()
                }),
                &target
            ),
            Ok(Status::On)
        );
    }

    #[test]
    fn startup_windows_malformed_foreign_and_oversized_values_are_not_off() {
        let target = command(r"C:\Apps\AnyPic.exe");
        for value in [
            Value {
                kind: 4,
                data: target.clone(),
            },
            Value {
                kind: REG_SZ,
                data: Vec::new(),
            },
            Value {
                kind: REG_SZ,
                data: vec![1],
            },
            Value {
                kind: REG_SZ,
                data: vec![1, 0, 1, 0],
            },
            Value {
                kind: REG_SZ,
                data: vec![0xd800, 0],
            },
            Value {
                kind: REG_SZ,
                data: vec![0; 262],
            },
            Value {
                kind: REG_SZ,
                data: command(r"C:\Other\AnyPic.exe"),
            },
        ] {
            assert!(registered_status(Some(value), &target).is_err());
        }
    }

    #[test]
    fn startup_windows_changes_only_its_named_value_and_is_idempotent() {
        let registry = FakeRegistry::new();
        let target = command(r"C:\Apps\AnyPic.exe");
        let foreign = Value {
            kind: REG_SZ,
            data: command(r"C:\Other\Other.exe"),
        };
        registry
            .values
            .lock()
            .unwrap()
            .insert("OtherProgram".to_owned(), foreign.clone());
        set_registration(&registry, &target, true).unwrap();
        set_registration(&registry, &target, true).unwrap();
        assert_eq!(*registry.writes.lock().unwrap(), 1);
        assert_eq!(
            registered_status(registry.read().unwrap(), &target),
            Ok(Status::On)
        );
        set_registration(&registry, &target, false).unwrap();
        set_registration(&registry, &target, false).unwrap();
        assert_eq!(*registry.writes.lock().unwrap(), 2);
        assert_eq!(registry.read().unwrap(), None);
        assert_eq!(
            registry.values.lock().unwrap().get("OtherProgram"),
            Some(&foreign)
        );
    }

    #[test]
    fn startup_windows_conflicting_value_is_neither_overwritten_nor_deleted() {
        let registry = FakeRegistry::new();
        let target = command(r"C:\Apps\AnyPic.exe");
        let foreign = Value {
            kind: REG_SZ,
            data: command(r"C:\Elsewhere\Other.exe"),
        };
        registry
            .values
            .lock()
            .unwrap()
            .insert(VALUE_NAME.to_owned(), foreign.clone());
        assert!(set_registration(&registry, &target, true).is_err());
        assert!(set_registration(&registry, &target, false).is_err());
        assert_eq!(*registry.writes.lock().unwrap(), 0);
        assert_eq!(registry.read().unwrap(), Some(foreign));
    }

    #[test]
    fn startup_windows_denied_read_never_attempts_a_mutation() {
        let mut registry = FakeRegistry::new();
        registry.error = Some("access denied".to_owned());
        let target = command(r"C:\Apps\AnyPic.exe");
        assert!(set_registration(&registry, &target, true).is_err());
        assert!(set_registration(&registry, &target, false).is_err());
        assert_eq!(*registry.writes.lock().unwrap(), 0);
    }
}
