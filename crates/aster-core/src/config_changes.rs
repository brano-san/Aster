use crate::config::Config;
use toml::Value;

pub(crate) fn terminal_options(old: &Config, new: &Config) -> bool {
    let (a, b) = (&old.terminal, &new.terminal);
    a.scrollback_lines != b.scrollback_lines || a.cursor != b.cursor || a.cursor_blink != b.cursor_blink
        || a.word_separator != b.word_separator || a.multiplexer_integration != b.multiplexer_integration
        || a.grapheme_clusters != b.grapheme_clusters || a.detect_progress != b.detect_progress
        || a.images != b.images || a.images_memory_mb != b.images_memory_mb || a.image_file_transfer != b.image_file_transfer
        || a.archive_history_mb != b.archive_history_mb || old.appearance.animations != new.appearance.animations
}

pub(crate) fn style(old: &Config, new: &Config) -> bool {
    let (a, b) = (&old.appearance, &new.appearance);
    a.color_scheme != b.color_scheme || a.light_color_scheme != b.light_color_scheme || a.color_scheme_mode != b.color_scheme_mode
        || a.ui_from_scheme != b.ui_from_scheme || a.opacity != b.opacity || a.backdrop != b.backdrop
        || old.colors != new.colors || old.font.faint_opacity != new.font.faint_opacity
        || old.terminal.draw_bold_text_in_bright_colors != new.terminal.draw_bold_text_in_bright_colors
        || old.tab_rules_override_profile != new.tab_rules_override_profile
}

fn update<T: serde::Serialize + serde::de::DeserializeOwned>(section: &mut T, field: &str, value: &Value) -> Result<(), String> {
    let mut table = Value::try_from(&*section).map_err(|e| e.to_string())?;
    table.as_table_mut().expect("settings section").insert(field.to_owned(), value.clone());
    *section = table.try_into().map_err(|e: toml::de::Error| e.message().to_owned())?;
    Ok(())
}

type Apply = fn(&mut Config, &str, &Value) -> Result<(), String>;

pub(crate) fn section(config: &Config, key: &str, value: &Value) -> Option<Result<Config, String>> {
    let (name, field) = key.split_once('.')?;
    if field.contains('.') { return None; }
    let apply: Apply = match name {
        "mouse" => |c, field, value| update(&mut c.mouse, field, value),
        "font" => |c, field, value| update(&mut c.font, field, value),
        "window" => |c, field, value| update(&mut c.window, field, value),
        "appearance" => |c, field, value| update(&mut c.appearance, field, value),
        "terminal" => |c, field, value| update(&mut c.terminal, field, value),
        _ => return None,
    };
    let mut next = config.clone();
    Some(apply(&mut next, field, value).map(|()| next))
}

#[cfg(test)]
#[path = "../test/config_changes.rs"]
mod tests;
