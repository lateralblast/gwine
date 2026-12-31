//! Operation, EMS and schedule modes. Port of the enums in goodwe/inverter.py and goodwe/sensor.py.

/// Inverter operation mode (Python `OperationMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationMode {
    General = 0,
    OffGrid = 1,
    Backup = 2,
    Eco = 3,
    PeakShaving = 4,
    SelfUse = 5,
    EcoCharge = 98,
    EcoDischarge = 99,
}

impl OperationMode {
    pub fn from_code(code: i64) -> Option<Self> {
        Some(match code {
            0 => Self::General,
            1 => Self::OffGrid,
            2 => Self::Backup,
            3 => Self::Eco,
            4 => Self::PeakShaving,
            5 => Self::SelfUse,
            98 => Self::EcoCharge,
            99 => Self::EcoDischarge,
            _ => return None,
        })
    }

    pub fn code(self) -> i64 {
        self as i64
    }
}

/// Energy management system mode (Python `EMSMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmsMode {
    Auto = 1,
    ChargePv = 2,
    DischargePv = 3,
    ImportAc = 4,
    ExportAc = 5,
    Conserve = 6,
    OffGrid = 7,
    BatteryStandby = 8,
    BuyPower = 9,
    SellPower = 10,
    ChargeBattery = 11,
    DischargeBattery = 12,
}

impl EmsMode {
    pub fn from_code(code: i64) -> Option<Self> {
        Some(match code {
            1 => Self::Auto,
            2 => Self::ChargePv,
            3 => Self::DischargePv,
            4 => Self::ImportAc,
            5 => Self::ExportAc,
            6 => Self::Conserve,
            7 => Self::OffGrid,
            8 => Self::BatteryStandby,
            9 => Self::BuyPower,
            10 => Self::SellPower,
            11 => Self::ChargeBattery,
            12 => Self::DischargeBattery,
            _ => return None,
        })
    }

    pub fn code(self) -> i64 {
        self as i64
    }
}

/// Eco mode / schedule type (Python `ScheduleType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleType {
    EcoMode = 0,
    DryContactLoad = 1,
    DryContactSmartLoad = 2,
    PeakShaving = 3,
    BackupMode = 4,
    SmartChargeMode = 5,
    EcoMode745 = 6,
    NotSet = 85,
}

impl ScheduleType {
    /// Detect the schedule type from its on/off value. Negative values are the "off" form.
    pub fn detect(value: i64) -> Option<Self> {
        Some(match value {
            0 | -1 => Self::EcoMode,
            1 | -2 => Self::DryContactLoad,
            2 | -3 => Self::DryContactSmartLoad,
            3 | -4 => Self::PeakShaving,
            4 | -5 => Self::BackupMode,
            5 | -6 => Self::SmartChargeMode,
            6 | -7 => Self::EcoMode745,
            85 => Self::NotSet,
            _ => return None,
        })
    }

    /// Unit of the power parameter.
    pub fn power_unit(self) -> &'static str {
        match self {
            Self::PeakShaving => "W",
            _ => "%",
        }
    }

    /// Human readable power value from the register value.
    pub fn decode_power(self, value: i64) -> i64 {
        match self {
            Self::PeakShaving => value * 10,
            Self::EcoMode745 => value / 10, // Python int(value / 10) truncates toward zero
            Self::NotSet => {
                if (-100..=100).contains(&value) {
                    value
                } else {
                    value / 10
                }
            }
            _ => value,
        }
    }

    /// Register value from the human readable power value.
    pub fn encode_power(self, value: i64) -> i64 {
        match self {
            Self::PeakShaving => value / 10,
            Self::EcoMode745 => value * 10,
            _ => value,
        }
    }

    /// Whether a human readable power value fits the allowed range.
    pub fn is_in_range(self, value: i64) -> bool {
        match self {
            Self::EcoMode => (-100..=100).contains(&value),
            Self::EcoMode745 => (-1000..=1000).contains(&value),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_mode_codes_match_python() {
        assert_eq!(OperationMode::Eco.code(), 3);
        assert_eq!(OperationMode::EcoDischarge.code(), 99);
        assert_eq!(OperationMode::from_code(5), Some(OperationMode::SelfUse));
        assert_eq!(OperationMode::from_code(6), None);
    }

    #[test]
    fn ems_mode_codes_match_python() {
        assert_eq!(EmsMode::Auto.code(), 1);
        assert_eq!(EmsMode::DischargeBattery.code(), 12);
        assert_eq!(EmsMode::from_code(0), None);
        assert_eq!(EmsMode::from_code(13), None);
    }

    #[test]
    fn schedule_type_detects_on_and_off_values() {
        assert_eq!(ScheduleType::detect(0), Some(ScheduleType::EcoMode));
        assert_eq!(ScheduleType::detect(-1), Some(ScheduleType::EcoMode));
        assert_eq!(ScheduleType::detect(-7), Some(ScheduleType::EcoMode745));
        assert_eq!(ScheduleType::detect(85), Some(ScheduleType::NotSet));
        assert_eq!(ScheduleType::detect(42), None);
    }

    #[test]
    fn schedule_power_conversions() {
        assert_eq!(ScheduleType::PeakShaving.decode_power(300), 3000);
        assert_eq!(ScheduleType::PeakShaving.encode_power(3000), 300);
        assert_eq!(ScheduleType::EcoMode745.decode_power(-125), -12);
        assert_eq!(ScheduleType::EcoMode745.encode_power(-12), -120);
        assert_eq!(ScheduleType::NotSet.decode_power(50), 50);
        assert_eq!(ScheduleType::NotSet.decode_power(1000), 100);
        assert_eq!(ScheduleType::PeakShaving.power_unit(), "W");
        assert_eq!(ScheduleType::EcoMode.power_unit(), "%");
    }

    #[test]
    fn schedule_range_checks() {
        assert!(ScheduleType::EcoMode.is_in_range(100));
        assert!(!ScheduleType::EcoMode.is_in_range(101));
        assert!(ScheduleType::EcoMode745.is_in_range(-1000));
        assert!(ScheduleType::PeakShaving.is_in_range(100_000));
    }
}
