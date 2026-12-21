// Modified by MOSS-dev-code, 2026-12;
pub(crate) struct Text {
    pub(crate) title: &'static str,
    pub(crate) focus: &'static str,
    pub(crate) short_break: &'static str,
    pub(crate) long_break: &'static str,
    pub(crate) focus_hint: &'static str,
    pub(crate) short_hint: &'static str,
    pub(crate) long_hint: &'static str,
    pub(crate) round: &'static str,
    pub(crate) start: &'static str,
    pub(crate) pause: &'static str,
    pub(crate) resume: &'static str,
    pub(crate) reset: &'static str,
    pub(crate) skip: &'static str,
    pub(crate) focus_done_title: &'static str,
    pub(crate) focus_done_body: &'static str,
    pub(crate) break_done_title: &'static str,
    pub(crate) break_done_body: &'static str,
    pub(crate) settings_summary: &'static str,
    pub(crate) settings_auto: &'static str,
    pub(crate) settings_auto_note: &'static str,
    pub(crate) settings_focus: &'static str,
    pub(crate) settings_short: &'static str,
    pub(crate) settings_long: &'static str,
    pub(crate) settings_every: &'static str,
    pub(crate) settings_hint: &'static str,
    pub(crate) settings_open: &'static str,
    pub(crate) settings_open_button: &'static str,
}

const EN: Text = Text {
    title: "Pomodoro",
    focus: "Focus",
    short_break: "Short break",
    long_break: "Long break",
    focus_hint: "Stay focused, then take a break",
    short_hint: "Relax a little before the next focus session",
    long_hint: "Round complete. Take a longer break",
    round: "Round {} / {}",
    start: "Start",
    pause: "Pause",
    resume: "Resume",
    reset: "Reset",
    skip: "Skip",
    focus_done_title: "Focus session finished",
    focus_done_body: "You finished focus session {}. Time for a break.",
    break_done_title: "Break finished",
    break_done_body: "Ready for the next focus session?",
    settings_summary: "{} focus sessions completed",
    settings_auto: "Start the next phase automatically",
    settings_auto_note: "When off, wait for you to start each phase.",
    settings_focus: "Focus minutes",
    settings_short: "Short break minutes",
    settings_long: "Long break minutes",
    settings_every: "Focus sessions per long break",
    settings_hint: "Changing a duration restarts the current round from Focus.",
    settings_open: "Show the Pomodoro page on the island",
    settings_open_button: "Open",
};

const ZH_CN: Text = Text {
    title: "番茄时钟",
    focus: "专注",
    short_break: "短休息",
    long_break: "长休息",
    focus_hint: "保持专注，完成后休息一下",
    short_hint: "放松一下，准备下一轮专注",
    long_hint: "这一轮完成了，好好休息",
    round: "本轮 {} / {}",
    start: "开始",
    pause: "暂停",
    resume: "继续",
    reset: "重置",
    skip: "跳过",
    focus_done_title: "专注完成",
    focus_done_body: "已完成第 {} 个番茄，休息一下吧。",
    break_done_title: "休息结束",
    break_done_body: "准备好开始下一轮专注了吗？",
    settings_summary: "已完成 {} 个专注时段",
    settings_auto: "完成后自动开始下一阶段",
    settings_auto_note: "关闭时，每段结束后等待你手动开始。",
    settings_focus: "专注时长（分钟）",
    settings_short: "短休息时长（分钟）",
    settings_long: "长休息时长（分钟）",
    settings_every: "每几个专注后长休息",
    settings_hint: "修改时长后，会从专注阶段重新开始本轮。",
    settings_open: "在灵动岛上打开番茄时钟页面",
    settings_open_button: "打开",
};

pub(crate) fn text(language: &str) -> &'static Text {
    if language == "zh_cn" { &ZH_CN } else { &EN }
}

pub(crate) fn fill(template: &str, value: &str) -> String {
    template.replacen("{}", value, 1)
}

pub(crate) fn fill2(template: &str, first: &str, second: &str) -> String {
    fill(&fill(template, first), second)
}
