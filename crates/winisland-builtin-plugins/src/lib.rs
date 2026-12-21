// Modified by MOSS-dev-code, 2026-12;
pub mod calendar;
mod geometry;
mod json;
pub mod pomodoro;
pub mod sedentary;
pub mod timer;
pub mod todo;
pub mod water;

use winisland_plugin_api::PluginDescriptorV2;

pub struct BuiltinPlugin {
    pub descriptor: PluginDescriptorV2,
    pub name_key: &'static str,
    pub description_key: &'static str,
}

/// Every built-in plugin that adds user-facing behavior must register at least one
/// assistant tool from its `create` function, so LingoSoul can invoke the feature.
pub fn builtin_plugins() -> [BuiltinPlugin; 6] {
    [
        BuiltinPlugin {
            descriptor: calendar::descriptor(),
            name_key: "page_calendar",
            description_key: "plugin_calendar_description",
        },
        BuiltinPlugin {
            descriptor: timer::descriptor(),
            name_key: "page_timer",
            description_key: "plugin_timer_description",
        },
        BuiltinPlugin {
            descriptor: todo::descriptor(),
            name_key: "page_todo",
            description_key: "plugin_todo_description",
        },
        BuiltinPlugin {
            descriptor: pomodoro::descriptor(),
            name_key: "page_pomodoro",
            description_key: "plugin_pomodoro_description",
        },
        BuiltinPlugin {
            descriptor: sedentary::descriptor(),
            name_key: "page_sedentary",
            description_key: "plugin_sedentary_description",
        },
        BuiltinPlugin {
            descriptor: water::descriptor(),
            name_key: "page_water",
            description_key: "plugin_water_description",
        },
    ]
}
