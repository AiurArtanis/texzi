//! Applicability of the manifest's TargetDeviceFamily on the running Windows installation.

use super::{PACKAGE_NS, VerifyError, parse_version};
use roxmltree::Node;
use std::{mem::size_of_val, ptr::null_mut};
use windows_sys::Win32::System::SystemInformation::{
    RtlConvertDeviceFamilyInfoToString, RtlGetDeviceFamilyInfoEnum,
};

pub(super) struct DeviceFamily {
    pub(super) name: String,
    pub(super) version: [u16; 4],
}

impl DeviceFamily {
    pub(super) fn current() -> Result<Self, VerifyError> {
        let mut packed = 0;
        let mut name = [0u16; 128];
        let mut form = [0u16; 128];
        let mut name_bytes = size_of_val(&name) as u32;
        let mut form_bytes = size_of_val(&form) as u32;
        // Both Windows 10 APIs query the running OS. The converter takes both
        // writable buffers and their capacities in bytes, even when only the family is needed.
        let status = unsafe {
            RtlGetDeviceFamilyInfoEnum(&mut packed, null_mut(), null_mut());
            RtlConvertDeviceFamilyInfoToString(
                &mut name_bytes,
                &mut form_bytes,
                name.as_mut_ptr(),
                form.as_mut_ptr(),
            )
        };
        if status != 0 || packed == 0 {
            return Err(VerifyError::UnknownSystem);
        }
        let end = name
            .iter()
            .position(|&unit| unit == 0)
            .filter(|&len| len > 0)
            .ok_or(VerifyError::UnknownSystem)?;
        Ok(Self {
            name: String::from_utf16(&name[..end]).map_err(|_| VerifyError::UnknownSystem)?,
            version: [
                (packed >> 48) as u16,
                (packed >> 32) as u16,
                (packed >> 16) as u16,
                packed as u16,
            ],
        })
    }

    pub(super) fn check_manifest(&self, package: Node<'_, '_>) -> Result<(), VerifyError> {
        let mut dependencies = package
            .children()
            .filter(|n| n.has_tag_name((PACKAGE_NS, "Dependencies")));
        let dependencies = dependencies
            .next()
            .filter(|_| dependencies.next().is_none())
            .ok_or(VerifyError::InvalidPackage)?;
        let mut targets = dependencies
            .children()
            .filter(|n| n.has_tag_name((PACKAGE_NS, "TargetDeviceFamily")))
            .peekable();
        if targets.peek().is_none() {
            return Err(VerifyError::InvalidPackage);
        }
        let mut specific = None;
        let mut universal = None;
        for target in targets {
            let name = target
                .attribute("Name")
                .filter(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                })
                .ok_or(VerifyError::InvalidPackage)?;
            let minimum = device_version(target.attribute("MinVersion"))?;
            // MaxVersionTested describes OS compatibility behaviour, not an upper bound.
            device_version(target.attribute("MaxVersionTested"))?;
            let slot = if self.name.eq_ignore_ascii_case(name) {
                &mut specific
            } else if name.eq_ignore_ascii_case("Windows.Universal") {
                &mut universal
            } else {
                continue;
            };
            if slot.replace(minimum).is_some() {
                return Err(VerifyError::InvalidPackage);
            }
        }
        // A matching child family overrides the Universal default in either XML order.
        let minimum = specific
            .or(universal)
            .ok_or(VerifyError::WrongDeviceFamily)?;
        if self.version < minimum {
            return Err(VerifyError::WindowsTooOld {
                minimum,
                current: self.version,
            });
        }
        Ok(())
    }
}

fn device_version(value: Option<&str>) -> Result<[u16; 4], VerifyError> {
    let value = value.ok_or(VerifyError::InvalidPackage)?;
    if value.split('.').any(|part| {
        (part.len() > 1 && part.starts_with('0')) || !part.bytes().all(|b| b.is_ascii_digit())
    }) {
        return Err(VerifyError::InvalidPackage);
    }
    parse_version(value).ok_or(VerifyError::InvalidPackage)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(name: &str, min: &str, tested: &str) -> String {
        format!(
            r#"<TargetDeviceFamily Name="{name}" MinVersion="{min}" MaxVersionTested="{tested}"/>"#
        )
    }

    fn check(current: [u16; 4], targets: &str) -> Result<(), VerifyError> {
        let xml = format!(
            r#"<Package xmlns="{PACKAGE_NS}"><Dependencies>{targets}</Dependencies></Package>"#
        );
        let doc = roxmltree::Document::parse(&xml).unwrap();
        DeviceFamily {
            name: "Windows.Desktop".into(),
            version: current,
        }
        .check_manifest(doc.root_element())
    }

    #[test]
    fn minimum_includes_servicing_revision_and_tested_version_is_not_a_ceiling() {
        let win10 = [10, 0, 19045, 4046];
        for min in ["10.0.19044.65535", "10.0.19045.4045", "10.0.19045.4046"] {
            assert_eq!(
                check(win10, &target("Windows.Desktop", min, "10.0.26100.0")),
                Ok(())
            );
        }
        for (text, minimum) in [
            ("10.0.19045.4047", [10, 0, 19045, 4047]),
            ("10.0.22621.0", [10, 0, 22621, 0]),
        ] {
            assert_eq!(
                check(win10, &target("Windows.Desktop", text, "10.0.26100.0")),
                Err(VerifyError::WindowsTooOld {
                    minimum,
                    current: win10
                })
            );
        }
        let win11 = [10, 0, 26100, 1];
        for tested in ["10.0.19045.0", "10.0.27000.0"] {
            assert_eq!(
                check(win11, &target("Windows.Desktop", "10.0.19041.0", tested)),
                Ok(())
            );
        }
    }

    #[test]
    fn device_specific_minimum_overrides_universal_in_either_order() {
        let current = [10, 0, 19045, 1];
        let min10 = "10.0.19041.0";
        let min11 = "10.0.22621.0";
        let high = [10, 0, 22621, 0];
        let wrong = target("Windows.Xbox", min10, min11);
        assert_eq!(check(current, &wrong), Err(VerifyError::WrongDeviceFamily));
        assert_eq!(
            check(
                current,
                &(wrong + &target("Windows.Universal", min10, min11))
            ),
            Ok(())
        );
        for (desktop, universal, expected) in [
            (
                min11,
                min10,
                Err(VerifyError::WindowsTooOld {
                    minimum: high,
                    current,
                }),
            ),
            (min10, min11, Ok(())),
        ] {
            let a = target("Windows.Desktop", desktop, min11);
            let b = target("Windows.Universal", universal, min11);
            assert_eq!(check(current, &format!("{a}{b}")), expected);
            assert_eq!(check(current, &format!("{b}{a}")), expected);
        }
    }

    #[test]
    fn missing_ambiguous_and_malformed_family_declarations_are_rejected() {
        let current = [10, 0, 26100, 0];
        let good = target("Windows.Desktop", "10.0.19041.0", "10.0.26100.0");
        for invalid in [
            String::new(),
            format!("{good}{good}"),
            format!("<Unrelated>{good}</Unrelated>"),
            good.replace(
                "<TargetDeviceFamily ",
                "<TargetDeviceFamily xmlns='urn:other' ",
            ),
            good.replace("10.0.19041.0", "10.0.19041.65536"),
            good.replace("10.0.19041.0", "10.+0.19041.0"),
            good.replace("10.0.26100.0", "10.0.26100"),
            format!(
                "{good}{}",
                target("bad family", "10.0.19041.0", "10.0.26100.0")
            ),
        ] {
            assert_eq!(
                check(current, &invalid),
                Err(VerifyError::InvalidPackage),
                "{invalid}"
            );
        }
    }
}
