//! Model tags and serial-number based detection. Port of goodwe/model.py.
//!
//! Inverter model codes are embedded in the serial number, so detection is substring matching.

pub const PLATFORM_105_MODELS: &[&str] = &["ESU", "EMU", "ESA", "BPS", "BPU", "EMJ", "IJL"];
pub const PLATFORM_205_MODELS: &[&str] = &["ETU", "ETL", "ETR", "BHN", "EHU", "BHU", "EHR", "BTU"];
pub const PLATFORM_745_LV_MODELS: &[&str] = &[
    "ESN", "EBN", "EMN", "SPN", "ERN", "ESC", "HLB", "HMB", "HBB", "EOA",
];
pub const PLATFORM_745_HV_MODELS: &[&str] = &[
    "ETT", "HTA", "HUB", "AEB", "SPB", "CUB", "EUB", "HEB", "ERB", "BTT", "ETF", "ARB", "URB", "EBR",
    "NAH", // ESA/EHA-G20
];
pub const PLATFORM_753_MODELS: &[&str] = &["AES", "HHI", "ABP", "EHB", "HSB", "HUA", "CUA"];

/// Tags for the ET/EH/BT/BH family (platforms 205, 745, 753), plus Qianhai tags.
pub const ET_MODEL_TAGS: &[&str] = &[
    "ETU", "ETL", "ETR", "BHN", "EHU", "BHU", "EHR", "BTU", //
    "ESN", "EBN", "EMN", "SPN", "ERN", "ESC", "HLB", "HMB", "HBB", "EOA", //
    "ETT", "HTA", "HUB", "AEB", "SPB", "CUB", "EUB", "HEB", "ERB", "BTT", "ETF", "ARB", "URB", "EBR",
    "NAH", //
    "AES", "HHI", "ABP", "EHB", "HSB", "HUA", "CUA", //
    "ETC", "BTC", "BTN",
];

/// Tags for the ES/EM/BP family (platform 105).
pub const ES_MODEL_TAGS: &[&str] = PLATFORM_105_MODELS;

/// Tags for the DT/MS/D-NS/XS family.
pub const DT_MODEL_TAGS: &[&str] = &[
    "DTU", "DTS", "KMT", "MSU", "MST", "MSC", "DSN", "DTN", "DST", "NSU", "SSN", "SST", "SSX", "SSY",
    "PSB", "PSC",
];

pub const SINGLE_PHASE_MODELS: &[&str] = &[
    // DT
    "DSN", "DST", "NSU", "SSN", "SST", "SSX", "SSY", "MSU", "MST", "PSB", "PSC",
    // Found on third gen MS
    "MSC",
    // ET
    "EHB", "EHU", "EHR", "HSB",
    // ES Gen 2
    "ESN", "EMN", "ERN", "EBN", "HLB", "HMB", "HBB", "SPN", "NAH",
];

pub const MPPT3_MODELS: &[&str] = &[
    "MSU", "MST", "PSC", "MSC", "25KET", "29K9ET", "25KMT", "GW10K-ET20", "GW12K-ET20", "GW15K-ET20",
];

pub const MPPT4_MODELS: &[&str] = &["DTB", "KMT", "HSB", "EHB", "GW8K-EHA-G20", "GW10K-EHA-G20"];

pub const BAT_2_MODELS: &[&str] = &["25KET", "29K9ET"];

fn matches_any(serial: &str, models: &[&str]) -> bool {
    models.iter().any(|m| serial.contains(m))
}

pub fn is_single_phase(serial: &str) -> bool {
    matches_any(serial, SINGLE_PHASE_MODELS)
}

pub fn is_3_mppt(serial: &str) -> bool {
    matches_any(serial, MPPT3_MODELS)
}

pub fn is_4_mppt(serial: &str) -> bool {
    matches_any(serial, MPPT4_MODELS)
}

pub fn is_2_battery(serial: &str) -> bool {
    matches_any(serial, BAT_2_MODELS)
}

pub fn is_745_platform(serial: &str) -> bool {
    matches_any(serial, PLATFORM_745_LV_MODELS) || matches_any(serial, PLATFORM_745_HV_MODELS)
}

pub fn is_753_platform(serial: &str) -> bool {
    matches_any(serial, PLATFORM_753_MODELS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn et_tags_include_every_et_platform() {
        for list in [PLATFORM_205_MODELS, PLATFORM_745_LV_MODELS, PLATFORM_745_HV_MODELS, PLATFORM_753_MODELS] {
            for tag in list {
                assert!(ET_MODEL_TAGS.contains(tag), "{tag} missing from ET_MODEL_TAGS");
            }
        }
        // 205 (8) + 745 LV (10) + 745 HV (15) + 753 (7) + Qianhai (3)
        assert_eq!(ET_MODEL_TAGS.len(), 43);
    }

    #[test]
    fn detects_models_from_serial_number() {
        // Serial numbers are model code followed by digits and letters.
        assert!(is_4_mppt("GW10K-EHA-G20123"));
        assert!(is_single_phase("ESN1234567"));
        assert!(!is_single_phase("ETU1234567"));
        assert!(is_745_platform("ETT1234567"));
        assert!(is_753_platform("AES1234567"));
        assert!(is_2_battery("29K9ET123"));
    }
}
