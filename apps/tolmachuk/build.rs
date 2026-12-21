fn main() {
    // Translations (translations/<lang>/LC_MESSAGES/tolmachuk.po) are compiled
    // in. No context: the English text alone is the msgid, as for the texts
    // built in Rust (src/i18n.rs reads the same files).
    let config = slint_build::CompilerConfiguration::new()
        .with_bundled_translations("translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI compiles");
    println!("cargo:rerun-if-changed=translations");
}
