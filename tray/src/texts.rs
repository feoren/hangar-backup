//! The few words of the icon in the 12 languages of the Hangar family. German uses "du".

use hangar_backup_agent::Status;

pub struct Texts {
    idle: &'static str,
    saved: &'static str,
    missing: &'static str,
    failed: &'static str,
    running: &'static str,
    pub open: &'static str,
    pub quit: &'static str,
}

impl Texts {
    pub fn of(&self, status: Status) -> &'static str {
        match status {
            Status::Idle => self.idle,
            Status::Saved => self.saved,
            Status::Missing => self.missing,
            Status::Failed => self.failed,
            Status::Running => self.running,
        }
    }

    /// For a language tag such as `de-AT`; English when it is none of the 12.
    pub fn for_language(tag: &str) -> &'static Self {
        let base = tag.split(['-', '_']).next().unwrap_or_default();
        let found = LANGUAGES
            .iter()
            .find(|(language, _)| base.eq_ignore_ascii_case(language));
        found.map_or(&ENGLISH, |(_, texts)| texts)
    }
}

const ENGLISH: Texts = Texts {
    idle: "The agent is not running or has no job",
    saved: "Everything is backed up",
    missing: "A backup is missing",
    failed: "The last backup failed",
    running: "Backing up",
    open: "Show status",
    quit: "Close the icon",
};

const LANGUAGES: &[(&str, Texts)] = &[
    (
        "de",
        Texts {
            idle: "Der Agent läuft nicht oder hat keinen Auftrag",
            saved: "Alles ist gesichert",
            missing: "Ein Backup fehlt",
            failed: "Das letzte Backup ist fehlgeschlagen",
            running: "Backup läuft",
            open: "Status anzeigen",
            quit: "Symbol schließen",
        },
    ),
    (
        "el",
        Texts {
            idle: "Ο agent δεν εκτελείται ή δεν έχει εργασία",
            saved: "Έχει γίνει backup σε όλα",
            missing: "Λείπει ένα backup",
            failed: "Το τελευταίο backup απέτυχε",
            running: "Εκτελείται backup",
            open: "Εμφάνιση κατάστασης",
            quit: "Κλείσιμο εικονιδίου",
        },
    ),
    (
        "es",
        Texts {
            idle: "El agente no está en marcha o no tiene tareas",
            saved: "Todo está guardado",
            missing: "Falta una copia de seguridad",
            failed: "La última copia de seguridad falló",
            running: "Copia de seguridad en curso",
            open: "Mostrar estado",
            quit: "Cerrar el icono",
        },
    ),
    (
        "fr",
        Texts {
            idle: "L'agent ne fonctionne pas ou n'a aucune tâche",
            saved: "Tout est sauvegardé",
            missing: "Il manque une sauvegarde",
            failed: "La dernière sauvegarde a échoué",
            running: "Sauvegarde en cours",
            open: "Afficher l'état",
            quit: "Fermer l'icône",
        },
    ),
    (
        "it",
        Texts {
            idle: "L'agente non è in esecuzione o non ha attività",
            saved: "Il backup è completo",
            missing: "Manca un backup",
            failed: "L'ultimo backup non è riuscito",
            running: "Backup in corso",
            open: "Mostra stato",
            quit: "Chiudi l'icona",
        },
    ),
    (
        "ja",
        Texts {
            idle: "エージェントが動作していないか、ジョブがありません",
            saved: "すべてバックアップ済みです",
            missing: "バックアップが不足しています",
            failed: "前回のバックアップに失敗しました",
            running: "バックアップ中",
            open: "状態を表示",
            quit: "アイコンを閉じる",
        },
    ),
    (
        "pl",
        Texts {
            idle: "Agent nie działa lub nie ma zadań",
            saved: "Wszystko ma backup",
            missing: "Brakuje backupu",
            failed: "Ostatni backup się nie powiódł",
            running: "Trwa backup",
            open: "Pokaż stan",
            quit: "Zamknij ikonę",
        },
    ),
    (
        "pt",
        Texts {
            idle: "O agente não está em execução ou não tem tarefas",
            saved: "Está tudo guardado",
            missing: "Falta uma cópia de segurança",
            failed: "A última cópia de segurança falhou",
            running: "Cópia de segurança em curso",
            open: "Mostrar estado",
            quit: "Fechar o ícone",
        },
    ),
    (
        "ru",
        Texts {
            idle: "Агент не запущен или не имеет заданий",
            saved: "Всё сохранено в бэкапе",
            missing: "Не хватает бэкапа",
            failed: "Последний бэкап не удался",
            running: "Выполняется бэкап",
            open: "Показать состояние",
            quit: "Закрыть значок",
        },
    ),
    (
        "tr",
        Texts {
            idle: "Ajan çalışmıyor veya görevi yok",
            saved: "Her şeyin backup'ı alındı",
            missing: "Bir backup eksik",
            failed: "Son backup başarısız oldu",
            running: "Backup alınıyor",
            open: "Durumu göster",
            quit: "Simgeyi kapat",
        },
    ),
    (
        "zh",
        Texts {
            idle: "代理未运行或没有任务",
            saved: "全部已备份",
            missing: "缺少备份",
            failed: "上次备份失败",
            running: "正在备份",
            open: "显示状态",
            quit: "关闭图标",
        },
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_of_the_system_is_found() {
        let saved = |tag| Texts::for_language(tag).of(Status::Saved);
        assert_eq!(saved("de-AT"), "Alles ist gesichert");
        assert_eq!(saved("PT_BR"), "Está tudo guardado");
        for tag in ["en-US", "nl", ""] {
            assert_eq!(saved(tag), "Everything is backed up");
        }
        assert_eq!(LANGUAGES.len() + 1, 12);
    }
}
