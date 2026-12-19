//! Language pickers: a searchable list of languages, the ones the session's
//! engines handle first (see `tolmach_core::catalog`).

use eframe::egui::{self, Color32, RichText};
use tolmach_core::catalog::{check_language, engine_fits, Engines, LangProblem, Side};
use tolmach_core::config::{Endpoint, EngineRole, SessionConfig};
use tolmach_core::lang::{Lang, LangInfo, LANGUAGES};

pub const WARN: Color32 = Color32::from_rgb(220, 150, 50);

/// "Russian · Русский (ru)"; the native name only if the GUI font has its
/// letters.
pub fn label(ui: &egui::Ui, lang: &Lang) -> String {
    if lang.is_auto() {
        return "Detect automatically".into();
    }
    match lang.info() {
        Some(i) => {
            let native = i.native != i.english
                && ui
                    .ctx()
                    .fonts_mut(|f| f.has_glyphs(&egui::FontId::proportional(14.0), i.native));
            if native {
                format!("{} · {} ({lang})", i.english, i.native)
            } else {
                format!("{} ({lang})", i.english)
            }
        }
        None if lang.as_str().trim().is_empty() => "(none)".into(),
        None => lang.to_string(),
    }
}

/// "⚠ " if the GUI font has that sign, else "! ".
pub fn warn_mark(ui: &egui::Ui) -> &'static str {
    if ui
        .ctx()
        .fonts_mut(|f| f.has_glyph(&egui::FontId::proportional(14.0), '⚠'))
    {
        "⚠ "
    } else {
        "! "
    }
}

fn describe(problems: &[LangProblem], with_session: bool) -> String {
    problems
        .iter()
        .map(|p| {
            if with_session {
                format!("{}: {p}", p.session)
            } else {
                p.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A language picker. `problems(lang)` says what would not work with `lang`;
/// languages without problems come first. Returns true if `lang` changed.
pub fn picker(
    ui: &mut egui::Ui,
    id: &str,
    lang: &mut Lang,
    allow_auto: bool,
    problems: &dyn Fn(&Lang) -> Vec<LangProblem>,
    with_session: bool,
) -> bool {
    let mut changed = false;
    let id = egui::Id::unique(("lang_picker", id));
    let now = problems(lang);
    let mut text = RichText::new(label(ui, lang));
    if !now.is_empty() {
        text = RichText::new(format!("{}{}", warn_mark(ui), label(ui, lang))).color(WARN);
    }
    let combo = egui::ComboBox::from_id_salt(id)
        .selected_text(text)
        .width(250.0)
        .height(360.0)
        // clicks into the search and code fields must not close it
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            let search_id = id.with("search");
            let mut search: String = ui.data(|d| d.get_temp(search_id)).unwrap_or_default();
            let r = ui.add(
                egui::TextEdit::singleline(&mut search)
                    .hint_text("search")
                    .desired_width(f32::INFINITY),
            );
            if ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
            ui.data_mut(|d| d.insert_temp(search_id, search.clone()));
            let q = search.trim().to_lowercase();
            // 0: a name or the code starts with the query, 1: a name contains it
            let rank = |i: &LangInfo| -> Option<u8> {
                let (en, nat) = (i.english.to_lowercase(), i.native.to_lowercase());
                if q.is_empty()
                    || en.starts_with(&q)
                    || nat.starts_with(&q)
                    || i.code.starts_with(&q)
                {
                    Some(0)
                } else if en.contains(&q) || nat.contains(&q) {
                    Some(1)
                } else {
                    None
                }
            };
            let mut found: Vec<(u8, &LangInfo)> = LANGUAGES
                .iter()
                .filter_map(|i| rank(i).map(|r| (r, i)))
                .collect();
            found.sort_by_key(|(r, _)| *r);
            let mut pick =
                |ui: &mut egui::Ui, l: Lang, problems: &[LangProblem], lang: &mut Lang| {
                    let selected = lang.as_str().eq_ignore_ascii_case(l.as_str())
                        || (!l.is_auto() && !lang.is_auto() && lang.same_language(&l));
                    let mut t = RichText::new(label(ui, &l));
                    if !problems.is_empty() {
                        t = t.weak();
                    }
                    let mut r = ui.selectable_label(selected, t);
                    if !problems.is_empty() {
                        r = r.on_hover_text(describe(problems, with_session));
                    }
                    if r.clicked() {
                        *lang = l;
                        changed = true;
                        ui.data_mut(|d| d.remove::<String>(search_id));
                        ui.close();
                    }
                };
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    let mut bad = Vec::new();
                    if allow_auto && (q.is_empty() || "detect automatically auto".contains(&q)) {
                        let l = Lang::from("auto");
                        let p = problems(&l);
                        if p.is_empty() {
                            pick(ui, l, &p, lang);
                        } else {
                            bad.push((l, p));
                        }
                    }
                    for (_, i) in found {
                        let l = Lang::from(i.code);
                        let p = problems(&l);
                        if p.is_empty() {
                            pick(ui, l, &p, lang);
                        } else {
                            bad.push((l, p));
                        }
                    }
                    if !bad.is_empty() {
                        ui.separator();
                        ui.label(
                            RichText::new("Not handled by the selected engines (hover for why):")
                                .small()
                                .weak(),
                        );
                        for (l, p) in bad {
                            pick(ui, l, &p, lang);
                        }
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Other code:");
                // what is typed stays as typed while the field is in use; else the
                // field shows a code that is not just one from the list
                let code_id = id.with("code");
                let listed = lang.is_auto()
                    || lang
                        .info()
                        .is_some_and(|i| lang.as_str().eq_ignore_ascii_case(i.code));
                let mut code: String = ui.data(|d| d.get_temp(code_id)).unwrap_or_else(|| {
                    if listed {
                        String::new()
                    } else {
                        lang.0.clone()
                    }
                });
                let r = ui.add(
                    egui::TextEdit::singleline(&mut code)
                        .hint_text("e.g. eo, pt-BR")
                        .desired_width(90.0),
                );
                if r.has_focus() {
                    ui.data_mut(|d| d.insert_temp(code_id, code.clone()));
                } else {
                    ui.data_mut(|d| d.remove::<String>(code_id));
                }
                if r.changed() && !code.trim().is_empty() {
                    *lang = Lang::new(code.trim());
                    changed = true;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    ui.close();
                }
            });
        });
    if !now.is_empty() {
        combo.response.on_hover_text(describe(&now, with_session));
    }
    changed
}

/// Which way a session translates in a call: its `direction`, else judged
/// by what it listens to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Listens to a microphone: translates what I say.
    MeToThem,
    /// Listens to the virtual speaker the call app plays into.
    ThemToMe,
}

pub fn direction(s: &SessionConfig) -> Option<Direction> {
    match s.direction {
        Some(tolmach_core::models::Direction::Outgoing) => return Some(Direction::MeToThem),
        Some(tolmach_core::models::Direction::Incoming) => return Some(Direction::ThemToMe),
        None => {}
    }
    match s.input {
        Endpoint::Default | Endpoint::Device { .. } => Some(Direction::MeToThem),
        Endpoint::VirtualSpeaker { .. } => Some(Direction::ThemToMe),
        _ => None,
    }
}

/// Where my language (`mine`) or theirs is in session `s`: my language is
/// the source of a session that listens to me and the target of one that
/// listens to them.
pub fn pair_side(s: &SessionConfig, mine: bool) -> Option<Side> {
    match (direction(s), mine) {
        (Some(Direction::MeToThem), true) | (Some(Direction::ThemToMe), false) => Some(Side::Source),
        (Some(_), _) => Some(Side::Target),
        (None, _) => None,
    }
}

/// My (or their) language as the sessions have it, and whether they all
/// agree; None if no session has a direction.
pub fn pair_language(sessions: &[SessionConfig], mine: bool) -> Option<(Lang, bool)> {
    let langs: Vec<&Lang> = sessions
        .iter()
        .filter_map(|s| match pair_side(s, mine)? {
            Side::Source => Some(&s.source_lang),
            Side::Target => Some(&s.target_lang),
        })
        .collect();
    let same = langs.windows(2).all(|w| w[0].as_str().eq_ignore_ascii_case(w[1].as_str()));
    langs.first().map(|l| ((*l).clone(), same))
}

/// Sets my (or their) language in every session that has a direction.
pub fn set_pair_language(sessions: &mut [SessionConfig], mine: bool, lang: &Lang) {
    for s in sessions {
        match pair_side(s, mine) {
            Some(Side::Source) => s.source_lang = lang.clone(),
            Some(Side::Target) => s.target_lang = lang.clone(),
            None => {}
        }
    }
}

/// "I speak … / They speak …" over every session that has a direction.
/// Returns true if anything changed.
pub fn conversation_bar(ui: &mut egui::Ui, sessions: &mut [SessionConfig], engines: &Engines) -> bool {
    if !sessions.iter().any(|s| direction(s).is_some()) {
        return false;
    }
    let mut changed = false;
    ui.group(|ui| {
        ui.horizontal_wrapped(|ui| {
            for (mine, title) in [(true, "I speak"), (false, "They speak")] {
                ui.label(RichText::new(title).strong());
                let Some((mut lang, same)) = pair_language(sessions, mine) else { continue };
                let snapshot = sessions.to_vec();
                let problems = |l: &Lang| -> Vec<LangProblem> {
                    snapshot
                        .iter()
                        .filter_map(|s| pair_side(s, mine).map(|sd| check_language(engines, s, sd, l)))
                        .flatten()
                        .collect()
                };
                if picker(ui, if mine { "mine" } else { "theirs" }, &mut lang, false, &problems, true) {
                    set_pair_language(sessions, mine, &lang);
                    changed = true;
                }
                if !same {
                    ui.label(RichText::new("(differs)").small().color(WARN)).on_hover_text(
                        "The sessions use different languages here; picking one sets it in all of them.",
                    );
                }
                ui.add_space(16.0);
            }
        });
        ui.label(
            RichText::new(
                "Sets both directions at once: sessions that listen to a microphone translate from your \
                 language, sessions that listen to the virtual speaker translate into it.",
            )
            .small()
            .weak(),
        );
    });
    changed
}

/// An engine of the same role that would handle the session's languages,
/// preferring one of the same kind as `current`.
pub fn alternative(
    engines: &Engines,
    s: &SessionConfig,
    role: EngineRole,
    current: &str,
) -> Option<String> {
    let cur_kind = engines.get(current).map(|e| e.kind.as_str());
    let mut fits: Vec<(&String, bool)> = engines
        .iter()
        .filter(|(id, e)| {
            e.role == role
                && id.as_str() != current
                && engine_fits(e, &s.source_lang, &s.target_lang)
        })
        .map(|(id, e)| (id, Some(e.kind.as_str()) == cur_kind))
        .collect();
    fits.sort_by_key(|(_, same_kind)| !same_kind);
    fits.first().map(|(id, _)| (*id).clone())
}

/// What would not work with a session's languages and engines.
pub fn session_problems(s: &SessionConfig, engines: &Engines) -> Vec<LangProblem> {
    let mut problems = check_language(engines, s, Side::Source, &s.source_lang);
    problems.extend(check_language(engines, s, Side::Target, &s.target_lang));
    problems
}

/// Warnings for a session's languages, each with a button to switch to an
/// engine that handles them. Returns true if an engine was switched.
pub fn session_warnings(ui: &mut egui::Ui, s: &mut SessionConfig, engines: &Engines) -> bool {
    let mut changed = false;
    for p in session_problems(s, engines) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{}{p}", warn_mark(ui))).color(WARN));
            if let Some(alt) = alternative(engines, s, p.role, &p.engine) {
                if ui.small_button(format!("use {alt}")).clicked() {
                    let slot = match p.role {
                        EngineRole::Asr => &mut s.asr,
                        EngineRole::Mt => &mut s.mt,
                        EngineRole::Ast => &mut s.ast,
                        EngineRole::Tts => &mut s.tts,
                        EngineRole::S2s => &mut s.s2s,
                    };
                    *slot = Some(alt);
                    changed = true;
                }
            }
        });
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use tolmach_core::config::Config;

    const CFG: &str = "\
[engines.asr]\nrole='asr'\nkind='sherpa_online'\nmodel_dir='nemotron-3.5-asr'\n\
[engines.mt]\nrole='mt'\nkind='llama'\nmodel='translategemma.gguf'\n\
[engines.tts_en]\nrole='tts'\nkind='sherpa_tts'\nmodel_type='kokoro'\n\
[engines.tts_ru]\nrole='tts'\nkind='sherpa_tts'\nmodel='vits-piper-ru_RU-irina-medium'\n\
[[sessions]]\nname='out'\nsource_lang='ru'\ntarget_lang='en'\nasr='asr'\nmt='mt'\ntts='tts_en'\n\
input={kind='default'}\noutput={kind='virtual_mic',name='m'}\n\
[[sessions]]\nname='in'\nsource_lang='en'\ntarget_lang='ru'\nasr='asr'\nmt='mt'\ntts='tts_ru'\n\
input={kind='virtual_speaker',name='c'}\noutput={kind='default'}\n\
[[sessions]]\nname='file'\nsource_lang='de'\ntarget_lang='fr'\nmt='mt'\n\
input={kind='wav_file',path='a.wav'}\noutput={kind='null'}\n";

    #[test]
    fn conversation_pair() {
        let mut cfg = Config::from_toml_str(CFG).unwrap();
        let s = &mut cfg.sessions;
        assert!(direction(&s[0]) == Some(Direction::MeToThem));
        assert!(direction(&s[1]) == Some(Direction::ThemToMe));
        assert!(direction(&s[2]).is_none());
        assert_eq!(pair_language(s, true).map(|(l, same)| (l.to_string(), same)), Some(("ru".into(), true)));
        assert_eq!(pair_language(s, false).map(|(l, same)| (l.to_string(), same)), Some(("en".into(), true)));

        set_pair_language(s, false, &"uk".into());
        assert_eq!((s[0].source_lang.as_str(), s[0].target_lang.as_str()), ("ru", "uk"));
        assert_eq!((s[1].source_lang.as_str(), s[1].target_lang.as_str()), ("uk", "ru"));
        assert_eq!((s[2].source_lang.as_str(), s[2].target_lang.as_str()), ("de", "fr"));

        s[0].source_lang = "pl".into();
        assert_eq!(pair_language(s, true).map(|(_, same)| same), Some(false));
    }

    #[test]
    fn alternative_engine() {
        let mut cfg = Config::from_toml_str(CFG).unwrap();
        let s = &mut cfg.sessions[0];
        s.target_lang = "ru".into();
        assert_eq!(alternative(&cfg.engines, s, EngineRole::Tts, "tts_en").as_deref(), Some("tts_ru"));
        s.target_lang = "pt".into();
        assert_eq!(alternative(&cfg.engines, s, EngineRole::Tts, "tts_en"), None);
    }
}
