#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Ru,
    En,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        match code {
            "ru" => Some(Lang::Ru),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    pub fn from_locale(locale: &str) -> Lang {
        if locale.starts_with("ru") {
            Lang::Ru
        } else {
            Lang::En
        }
    }

    pub fn system() -> Lang {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(v) = std::env::var(var) {
                if !v.is_empty() {
                    return Lang::from_locale(&v);
                }
            }
        }
        Lang::En
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    ServiceNotRunning,
    StartService,
    NoDatabaseYet,
    NotSupportedWayland,
    AddAtLeastOneFolder,
}

pub fn tr(lang: Lang, msg: Msg) -> &'static str {
    match (lang, msg) {
        (Lang::Ru, Msg::ServiceNotRunning) => "Служба не запущена",
        (Lang::En, Msg::ServiceNotRunning) => "The service is not running",
        (Lang::Ru, Msg::StartService) => "Запустить службу",
        (Lang::En, Msg::StartService) => "Start service",
        (Lang::Ru, Msg::NoDatabaseYet) => "Служба ещё не создала базу",
        (Lang::En, Msg::NoDatabaseYet) => "The service has not created the database yet",
        (Lang::Ru, Msg::NotSupportedWayland) => "Не поддерживается в сессии Wayland",
        (Lang::En, Msg::NotSupportedWayland) => "Not supported in a Wayland session",
        (Lang::Ru, Msg::AddAtLeastOneFolder) => "Добавьте хотя бы одну папку",
        (Lang::En, Msg::AddAtLeastOneFolder) => "Add at least one folder",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_detection() {
        assert_eq!(Lang::from_locale("ru_RU.UTF-8"), Lang::Ru);
        assert_eq!(Lang::from_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(Lang::from_locale("de_DE"), Lang::En);
    }

    #[test]
    fn code_roundtrip() {
        for l in [Lang::Ru, Lang::En] {
            assert_eq!(Lang::from_code(l.code()), Some(l));
        }
        assert_eq!(Lang::from_code("fr"), None);
    }

    #[test]
    fn every_message_has_both_languages() {
        for m in [
            Msg::ServiceNotRunning,
            Msg::StartService,
            Msg::NoDatabaseYet,
            Msg::NotSupportedWayland,
            Msg::AddAtLeastOneFolder,
        ] {
            assert!(!tr(Lang::Ru, m).is_empty());
            assert!(!tr(Lang::En, m).is_empty());
        }
    }
}
