// SPDX-License-Identifier: MPL-2.0
//! Local player settings. Changing these values does not contact an ad,
//! telemetry or purchasing endpoint. 5.2 Win64 GetClassIDVirtualInternal
//! at 616f60 and 617ea0 identifies standalone assets 292 and 303.
//! From 5.3 the analytics and purchasing fields live in UnityConnectSettings.
use super::*;

const OLD_ADS: &str = "UnityEngine.Advertisements.UnityAdsManager";
const OLD_ANALYTICS: &str = "UnityEngine.Analytics.UnityAnalyticsManager";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let ads = if e.unity_version.starts_with("5.5.") || e.unity_version.starts_with("5.6.") {
        "UnityEngine.Connect.UnityAdsSettings"
    } else {
        OLD_ADS
    };
    let analytics = if e.unity_version.starts_with("5.2.") {
        OLD_ANALYTICS
    } else {
        "UnityEngine.Connect.UnityAnalyticsSettings"
    };
    for (owner, prefix, fields) in [
        (
            ads,
            "UnityAdsSettings",
            &["Enabled", "InitializeOnStartup", "TestMode"][..],
        ),
        (
            analytics,
            "UnityAnalyticsSettings",
            &[
                "Enabled",
                "InitializeOnStartup",
                "TestMode",
                "TestEventUrl",
                "TestConfigUrl",
            ],
        ),
        (
            "UnityEngine.Connect.UnityPurchasingSettings",
            "UnityPurchasingSettings",
            &["Enabled", "TestMode"],
        ),
        (
            "UnityEngine.Connect.CrashReportingSettings",
            "CrashReportingSettings",
            &["Enabled", "EventUrl"],
        ),
    ] {
        let standalone = matches!(owner, OLD_ADS | OLD_ANALYTICS);
        let source = if standalone { owner } else { CONNECT };
        for field in fields {
            let string = field.ends_with("Url");
            let mut name = field.to_string();
            name[..1].make_ascii_lowercase();
            let path = if standalone {
                format!("m_{field}")
            } else {
                format!("{prefix}.m_{field}")
            };
            let read = path.clone();
            on(
                vm,
                e,
                owner,
                &[&format!("get_{name}")],
                0,
                true,
                move |e, vm, _| {
                    let (f, _) = auto::static_fields(e, source)?;
                    let value = props::field(&f, &read);
                    if string {
                        return e.string(
                            vm,
                            match value {
                                Some(Field::String(s)) => s,
                                _ => "",
                            },
                        );
                    }
                    Ok(Some(Value::I32(i32::from(
                        props::num(value).unwrap_or(0.) != 0.,
                    ))))
                },
            );
            on(
                vm,
                e,
                owner,
                &[&format!("set_{name}")],
                1,
                true,
                move |e, vm, a| {
                    auto::static_fields(e, source)?;
                    let value = if string {
                        Field::String(text(vm, &a[0])?)
                    } else {
                        Field::Bool(bool_arg(&a[0])?)
                    };
                    auto::store(e, source, None, &path, value)?;
                    Ok(None)
                },
            );
        }
    }
    // 5.5+ moved platform data into UnityConnectSettings. SetPlatformEnabled
    // uses the full bit mask (72f830, 910210, 914cf0); SetGameId still
    // selects iOS/Android only. In 5.2-4 the mask setter is restricted too.
    let (source, bits_path, ios, android) = if ads == OLD_ADS {
        (ads, "m_EnabledPlatforms", "m_IosGameId", "m_AndroidGameId")
    } else {
        (
            CONNECT,
            "UnityAdsSettings.m_EnabledPlatforms",
            "UnityAdsSettings.m_IosGameId",
            "UnityAdsSettings.m_AndroidGameId",
        )
    };
    // UnityAdsSettings::SetPlatformEnabled (5.2 RVA 616ea0) accepts
    // iPhonePlayer and Android only. IsPlatformEnabled tests the bit.
    for set in [false, true] {
        on(
            vm,
            e,
            ads,
            &[if set {
                "SetPlatformEnabled"
            } else {
                "IsPlatformEnabled"
            }],
            1 + usize::from(set),
            true,
            move |e, _, a| {
                let platform = a[0].as_i32()?;
                let mask = 1u32.wrapping_shl(platform as u32);
                let (f, _) = auto::static_fields(e, source)?;
                let bits =
                    props::num(props::field(&f, bits_path)).unwrap_or_default() as i64 as u32;
                if !set {
                    return Ok(Some(Value::I32(i32::from(bits & mask != 0))));
                }
                if ads != OLD_ADS || matches!(platform, 8 | 11) {
                    let new = if bool_arg(&a[1])? {
                        bits | mask
                    } else {
                        bits & !mask
                    };
                    auto::store(e, source, None, bits_path, Field::Int(new.into()))?;
                }
                Ok(None)
            },
        );
        on(
            vm,
            e,
            ads,
            &[if set { "SetGameId" } else { "GetGameId" }],
            1 + usize::from(set),
            true,
            move |e, vm, a| {
                let path = match a[0].as_i32()? {
                    8 => ios,
                    11 => android,
                    other => {
                        e.warn(format!("UnityAdsSettings: unsupported platform {other}"));
                        return if set { Ok(None) } else { e.string(vm, "") };
                    }
                };
                let (f, _) = auto::static_fields(e, source)?;
                if set {
                    auto::store(e, source, None, path, Field::String(text(vm, &a[1])?))?;
                    Ok(None)
                } else {
                    e.string(
                        vm,
                        match props::field(&f, path) {
                            Some(Field::String(s)) => s,
                            _ => "",
                        },
                    )
                }
            },
        );
    }
}
