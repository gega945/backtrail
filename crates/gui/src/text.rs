use backtrail_core::i18n::Lang;

pub mod setup {
    use super::local;
    use backtrail_core::i18n::Lang;

    pub const LANGUAGE: &str = "Выберите язык / Choose a language";
    pub const SKIP: &str = "Пропустить / Skip";

    pub fn open(lang: Lang) -> &'static str {
        local(lang, "Мастер настройки…", "Setup wizard…")
    }

    pub struct Labels {
        pub back: &'static str,
        pub next: &'static str,
        pub cancel: &'static str,
        pub skip: &'static str,
        pub welcome: &'static str,
        pub local_only: &'static str,
        pub folders: &'static str,
        pub folder_help: &'static str,
        pub invalid_folder: &'static str,
        pub features: &'static str,
        pub starter: &'static str,
        pub ignored: &'static str,
        pub ignored_help: &'static str,
        pub finish: &'static str,
        pub start: &'static str,
        pub history: &'static str,
        pub background: &'static str,
    }

    pub fn labels(lang: Lang) -> Labels {
        let t = |ru, en| local(lang, ru, en);
        Labels {
            back: t("Назад", "Back"),
            next: t("Далее", "Next"),
            cancel: t("Отмена", "Cancel"),
            skip: t("Пропустить", "Skip"),
            welcome: t("Добро пожаловать в Backtrail", "Welcome to Backtrail"),
            local_only: t("Backtrail хранит журнал на этом компьютере. В новом профиле запись выключена, пока вы сами её не включите.", "Backtrail keeps its journal on this computer. A new profile records nothing until you explicitly enable it."),
            folders: t("Выберите папки", "Choose folders"),
            folder_help: t("Запись файлов охватывает только выбранные папки и учитывает исключения.", "File monitoring covers only the folders you select and respects exclusions."),
            invalid_folder: t("Укажите полный путь к существующей разрешённой папке.", "Enter an absolute path to an existing allowed folder."),
            features: t("Что записывать", "What to record"),
            starter: t("Отметить базовый набор", "Select starter features"),
            ignored: t("Игнорируемые папки", "Ignored folders"),
            ignored_help: t("Эти правила остаются в силе внутри выбранных папок. Изменить их можно в настройках.", "These rules still apply inside the selected folders. You can edit them in Settings."),
            finish: t("Готово", "Finish"),
            start: t("Запустить службу после сохранения", "Start the service after saving"),
            history: t("История начинается после включения записи. Более ранние действия не появятся в журнале.", "History begins when recording is enabled. Earlier activity will not appear in the journal."),
            background: t("Если служба уже запущена, новые настройки применятся сразу. Закрытие окна не останавливает службу.", "If the service is already running, the new settings take effect immediately. Closing the window does not stop the service."),
        }
    }
}

pub fn local(lang: Lang, ru: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Ru => ru,
        Lang::En => en,
    }
}

pub struct Labels {
    pub search: &'static str,
    pub hint: &'static str,
    pub find: &'static str,
    pub loading: &'static str,
    pub intro: &'static str,
    pub no_db: &'static str,
    pub empty: &'static str,
    pub retry: &'static str,
    pub error: &'static str,
    pub results: &'static str,
    pub too_many: &'static str,
    pub history: &'static str,
    pub choose: &'static str,
    pub missing: &'static str,
    pub last_path: &'static str,
    pub partial: &'static str,
}

pub fn labels(lang: Lang) -> Labels {
    let t = |ru, en| local(lang, ru, en);
    Labels {
        search: t("Поиск файлов", "File search"),
        hint: t("Имя файла или часть пути", "File name or part of a path"),
        find: t("Найти", "Search"),
        loading: t("Загрузка…", "Loading…"),
        intro: t("Введите имя файла, чтобы найти его в журнале.", "Enter a file name to find it in the journal."),
        no_db: t("Журнала пока нет. Он появится после запуска службы Backtrail. Для записи файлов включите наблюдение и выберите папки.", "There is no journal yet. Starting the Backtrail service creates one. To record file activity, enable monitoring and select folders."),
        empty: t("Совпадений в журнале нет. История начинается с момента включения наблюдения.", "No matches in the journal. History starts when monitoring is enabled."),
        retry: t("Обновить", "Refresh"),
        error: t("Не удалось прочитать журнал.", "Could not read the journal."),
        results: t("Совпадения", "Matches"),
        too_many: t("Показаны первые 200 совпадений. Уточните запрос.", "Showing the first 200 matches. Refine your search."),
        history: t("История файла", "File history"),
        choose: t("Выберите путь слева, чтобы открыть историю.", "Select a path on the left to open its history."),
        missing: t("Эта запись больше недоступна. Обновите поиск.", "This entry is no longer available. Refresh the search."),
        last_path: t("Последний путь в журнале", "Last path in the journal"),
        partial: t("Длинная история показана частично.", "This long history is shown in part."),
    }
}

pub fn operation(lang: Lang, op: &str, renamed: bool) -> &str {
    let t = |ru, en| local(lang, ru, en);
    match op {
        "create" => t("Создание", "Created"),
        "modify" => t("Изменение", "Modified"),
        "move" if renamed => t("Переименование", "Renamed"),
        "move" => t("Перемещение", "Moved"),
        "move_in" | "moved_to" => t(
            "Появление в отслеживаемой папке",
            "Arrived in a monitored folder",
        ),
        "move_out" | "moved_from" => t("Уход из отслеживаемой папки", "Left a monitored folder"),
        "delete" => t("Удаление", "Deleted"),
        "trash" => t("Перенос в корзину", "Moved to trash"),
        "bulk" => t("Массовая операция", "Bulk activity"),
        _ => op,
    }
}
