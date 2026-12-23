//! The few words of the icon in the 12 languages of the Hangar family. German uses "du".

use hangar_backup_agent::{Held, Status};

pub struct Texts {
    idle: &'static str,
    saved: &'static str,
    missing: &'static str,
    failed: &'static str,
    running: &'static str,
    pub open: &'static str,
    pub quit: &'static str,
    /// Why a due backup waits.
    held_battery: &'static str,
    held_metered: &'static str,
    /// `{jobs}` stands for their names.
    pub remind_failed: &'static str,
    pub remind_overdue: &'static str,
    pub versions_failed: &'static str,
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

    /// The line of the icon and the window. Why a due backup waits takes the place of the state
    /// only where one could run and nothing is wrong: an agent that does not run waits for nothing,
    /// and a failure stays in sight.
    pub fn line(&self, status: Status, held: Option<Held>) -> &'static str {
        match held {
            Some(reason) if matches!(status, Status::Saved | Status::Missing) => self.held(reason),
            _ => self.of(status),
        }
    }

    fn held(&self, reason: Held) -> &'static str {
        match reason {
            Held::Battery => self.held_battery,
            Held::Metered => self.held_metered,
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
    held_battery: "The backup waits: the computer runs on battery",
    held_metered: "The backup waits: the connection is metered",
    remind_failed: "The last backup failed: {jobs}",
    remind_overdue: "No good backup for too long: {jobs}",
    versions_failed: "The earlier versions could not be opened.",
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
            held_battery: "Das Backup wartet: Der Computer läuft mit Akku",
            held_metered: "Das Backup wartet: Die Verbindung ist getaktet",
            remind_failed: "Das letzte Backup ist fehlgeschlagen: {jobs}",
            remind_overdue: "Zu lange kein gutes Backup: {jobs}",
            versions_failed: "Die früheren Versionen konnten nicht geöffnet werden.",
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
            held_battery: "Το backup περιμένει: ο υπολογιστής λειτουργεί με μπαταρία",
            held_metered: "Το backup περιμένει: η σύνδεση χρεώνεται με τον όγκο",
            remind_failed: "Το τελευταίο backup απέτυχε: {jobs}",
            remind_overdue: "Εδώ και πολύ καιρό κανένα σωστό backup: {jobs}",
            versions_failed: "Δεν ήταν δυνατό το άνοιγμα των προηγούμενων εκδόσεων.",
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
            held_battery: "La copia de seguridad espera: el equipo funciona con batería",
            held_metered: "La copia de seguridad espera: la conexión es de uso medido",
            remind_failed: "La última copia de seguridad falló: {jobs}",
            remind_overdue: "Demasiado tiempo sin una copia de seguridad correcta: {jobs}",
            versions_failed: "No se pudieron abrir las versiones anteriores.",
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
            held_battery: "La sauvegarde attend : l'ordinateur est sur batterie",
            held_metered: "La sauvegarde attend : la connexion est limitée",
            remind_failed: "La dernière sauvegarde a échoué : {jobs}",
            remind_overdue: "Aucune sauvegarde correcte depuis trop longtemps : {jobs}",
            versions_failed: "Impossible d'ouvrir les versions précédentes.",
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
            held_battery: "Il backup attende: il computer è a batteria",
            held_metered: "Il backup attende: la connessione è a consumo",
            remind_failed: "L'ultimo backup è fallito: {jobs}",
            remind_overdue: "Nessun backup riuscito da troppo tempo: {jobs}",
            versions_failed: "Non è stato possibile aprire le versioni precedenti.",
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
            held_battery: "バックアップは待機中です: バッテリーで動作しています",
            held_metered: "バックアップは待機中です: 従量制の接続です",
            remind_failed: "前回のバックアップが失敗しました: {jobs}",
            remind_overdue: "長い間、正常なバックアップがありません: {jobs}",
            versions_failed: "以前のバージョンを開けませんでした。",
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
            held_battery: "Backup czeka: komputer działa na baterii",
            held_metered: "Backup czeka: połączenie jest taryfowe",
            remind_failed: "Ostatni backup nie powiódł się: {jobs}",
            remind_overdue: "Od zbyt dawna brak poprawnego backupu: {jobs}",
            versions_failed: "Nie udało się otworzyć poprzednich wersji.",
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
            held_battery: "A cópia de segurança aguarda: o computador está na bateria",
            held_metered: "A cópia de segurança aguarda: a ligação é limitada",
            remind_failed: "A última cópia de segurança falhou: {jobs}",
            remind_overdue: "Nenhuma cópia de segurança correta há tempo demais: {jobs}",
            versions_failed: "Não foi possível abrir as versões anteriores.",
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
            held_battery: "Бэкап ждёт: компьютер работает от батареи",
            held_metered: "Бэкап ждёт: подключение лимитное",
            remind_failed: "Последний бэкап не удался: {jobs}",
            remind_overdue: "Слишком давно нет исправного бэкапа: {jobs}",
            versions_failed: "Не удалось открыть предыдущие версии.",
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
            held_battery: "Backup bekliyor: bilgisayar pille çalışıyor",
            held_metered: "Backup bekliyor: bağlantı tarifeli",
            remind_failed: "Son backup başarısız oldu: {jobs}",
            remind_overdue: "Uzun süredir düzgün bir backup yok: {jobs}",
            versions_failed: "Önceki sürümler açılamadı.",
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
            held_battery: "备份正在等待：计算机正在使用电池",
            held_metered: "备份正在等待：当前为按流量计费的连接",
            remind_failed: "上次备份失败：{jobs}",
            remind_overdue: "太久没有成功的备份：{jobs}",
            versions_failed: "无法打开早期版本。",
        },
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_a_backup_waits_is_said_only_where_one_could_run() {
        let texts = &ENGLISH;
        let held = Some(Held::Battery);
        for (status, told) in [
            // The agent does not run: nothing waits for the battery.
            (Status::Idle, texts.idle),
            (Status::Saved, texts.held_battery),
            (Status::Missing, texts.held_battery),
            // What went wrong stays in sight.
            (Status::Failed, texts.failed),
            (Status::Running, texts.running),
        ] {
            assert_eq!(texts.line(status, held), told, "{status:?}");
            assert_eq!(texts.line(status, None), texts.of(status), "{status:?}");
        }
    }

    /// One language, one word for a backup.
    #[test]
    fn every_text_of_a_language_calls_a_backup_the_same() {
        for (language, word) in [
            ("de", "backup"),
            ("es", "copia"),
            ("fr", "sauvegarde"),
            ("pt", "cópia"),
            ("ru", "бэкап"),
            ("tr", "backup"),
        ] {
            let texts = Texts::for_language(language);
            for text in [
                texts.failed,
                texts.held_battery,
                texts.held_metered,
                texts.remind_failed,
                texts.remind_overdue,
            ] {
                assert!(text.to_lowercase().contains(word), "{language}: {text}");
            }
        }
        // As in Portugal.
        assert!(Texts::for_language("pt").held_metered.contains("ligação"));
    }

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
