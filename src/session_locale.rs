// Some login paths start the desktop without PAM's locale environment. Chromium
// then loses non-ASCII file names when converting paths to display names.
pub fn initialize() {
    if std::env::var_os("LANG").is_some_and(|value| !value.is_empty()) {
        return;
    }
    let lang = ["/etc/locale.conf", "/etc/default/locale"]
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .find_map(|contents| configured_lang(&contents).map(str::to_owned));
    std::env::set_var("LANG", lang.as_deref().unwrap_or("C.UTF-8"));
}

fn configured_lang(contents: &str) -> Option<&str> {
    contents.lines().rev().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        let value = value.split('#').next()?.trim().trim_matches(['"', '\'']);
        (key.trim() == "LANG" && !value.is_empty() && !value.contains('\0')).then_some(value)
    })
}

#[test]
fn reads_only_the_language_setting() {
    assert_eq!(configured_lang("# LANG=C\nLANGUAGE=en\nLANG=''"), None);
    assert_eq!(
        configured_lang("LANG=en_US.UTF-8\nLANG=\"zh_TW.UTF-8\" # local"),
        Some("zh_TW.UTF-8")
    );
}
