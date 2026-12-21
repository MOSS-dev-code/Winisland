// Modified by MOSS-dev-code, 2026-12;
pub(crate) struct Text {
    pub(crate) title: &'static str,
    pub(crate) reminder_title: &'static str,
    pub(crate) settings_summary: &'static str,
    pub(crate) settings_enabled: &'static str,
    pub(crate) settings_interval: &'static str,
    pub(crate) settings_break: &'static str,
    pub(crate) settings_interval_note: &'static str,
    pub(crate) settings_break_note: &'static str,
    pub(crate) settings_reset: &'static str,
    pub(crate) settings_reset_button: &'static str,
}

const EN: Text = Text {
    title: "Sedentary reminder",
    reminder_title: "Time to move",
    settings_summary: "Continuous use: {} min",
    settings_enabled: "Enable sedentary reminders",
    settings_interval: "Reminder interval (minutes)",
    settings_break: "Idle minutes that count as a break",
    settings_interval_note: "Remind me to move after this much continuous computer use.",
    settings_break_note: "Keyboard and mouse staying idle for this long restarts the continuous timer.",
    settings_reset: "Current continuous-use timer",
    settings_reset_button: "Restart",
};

const ZH_CN: Text = Text {
    title: "久坐提醒",
    reminder_title: "该起来活动一下了",
    settings_summary: "本次已连续使用 {} 分钟",
    settings_enabled: "开启久坐提醒",
    settings_interval: "提醒间隔（分钟）",
    settings_break: "离开多久算休息（分钟）",
    settings_interval_note: "连续使用电脑达到间隔后，提醒你起身活动。",
    settings_break_note: "键盘和鼠标静止达到这个时间后，本次连续使用会从头计时。",
    settings_reset: "本次连续使用计时",
    settings_reset_button: "重新计时",
};

pub(crate) fn text(language: &str) -> &'static Text {
    if language == "zh_cn" { &ZH_CN } else { &EN }
}

pub(crate) fn fill(template: &str, value: &str) -> String {
    template.replacen("{}", value, 1)
}

const ICON: &str = include_str!("../../../../resources/in_app/icons/chair.fill.svg");

pub(crate) fn icon_path() -> &'static str {
    let Some(start) = ICON.find("d=\"").map(|index| index + 3) else {
        return "";
    };
    let Some(length) = ICON[start..].find('"') else {
        return "";
    };
    &ICON[start..start + length]
}
