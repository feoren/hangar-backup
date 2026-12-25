//! The few words of the icon in the 12 languages of the Hangar family. German uses "du".

use hangar_backup_agent::{Held, Status};

use crate::reminder::Outage;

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
    /// The computer is paused; not the same as a job that is switched off.
    paused: &'static str,
    pub pause: &'static str,
    pub pause_hour: &'static str,
    pub pause_morning: &'static str,
    pub pause_open: &'static str,
    pub resume: &'static str,
    pub pause_failed: &'static str,
    unreachable: &'static str,
    stopped: &'static str,
    remind_unreachable: &'static str,
    remind_stopped: &'static str,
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

    /// The notice about a server or an agent that is gone, with what to do.
    pub fn remind_outage(&self, outage: Outage) -> &'static str {
        match outage {
            Outage::Agent => self.remind_stopped,
            Outage::Server => self.remind_unreachable,
        }
    }

    /// The line of the icon and the window. A stopped agent is said before anything else, a lost
    /// server before what follows from it; a pause says nothing of either. A pause takes the place of the state unless the agent
    /// does not run or something failed. Why a due backup waits takes the place of the state
    /// only where one could run and nothing is wrong: an agent that does not run waits for nothing,
    /// and a failure stays in sight.
    pub fn line(
        &self,
        status: Status,
        held: Option<Held>,
        paused: bool,
        outage: Option<Outage>,
    ) -> &'static str {
        if outage == Some(Outage::Agent) {
            return self.stopped;
        }
        if paused && shows_pause(status) {
            return self.paused;
        }
        if outage == Some(Outage::Server) && status != Status::Running {
            return self.unreachable;
        }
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

/// Whether a pause is what there is to say: not of an agent that does not run, and a failure
/// stays in sight.
pub fn shows_pause(status: Status) -> bool {
    !matches!(status, Status::Idle | Status::Failed)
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
    paused: "Backups are paused",
    pause: "Pause backups",
    pause_hour: "For one hour",
    pause_morning: "Until 6 in the morning",
    pause_open: "Until I resume",
    resume: "Resume",
    pause_failed: "The agent does not answer. The pause was not changed.",
    unreachable: "The backup server is not reachable",
    stopped: "The backup agent is not running",
    remind_unreachable: "Your backup server has not answered for hours, so nothing is backed up. Check that the server and its container are running and that this computer can reach it.",
    remind_stopped: "The backup agent is not running, so nothing is backed up. Restart the computer. If that does not help, start the Hangar Backup service as administrator or install the agent again.",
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
            paused: "Backups sind pausiert",
            pause: "Backups pausieren",
            pause_hour: "Für eine Stunde",
            pause_morning: "Bis 6 Uhr früh",
            pause_open: "Bis ich fortsetze",
            resume: "Fortsetzen",
            pause_failed:
                "Der Agent antwortet nicht. An der Backup-Pause hat sich nichts geändert.",
            unreachable: "Der Backup-Server ist nicht erreichbar",
            stopped: "Der Backup-Agent läuft nicht",
            remind_unreachable: "Dein Backup-Server antwortet seit Stunden nicht, es wird nichts gesichert. Prüfe, ob der Server und sein Container laufen und ob dieser Computer ihn erreicht.",
            remind_stopped: "Der Backup-Agent läuft nicht, es wird nichts gesichert. Starte den Computer neu. Hilft das nicht, starte als Administrator den Hangar-Backup-Dienst oder installiere den Agenten neu.",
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
            paused: "Τα backup έχουν τεθεί σε παύση",
            pause: "Παύση των backup",
            pause_hour: "Για μία ώρα",
            pause_morning: "Μέχρι τις 6 το πρωί",
            pause_open: "Μέχρι να συνεχίσω",
            resume: "Συνέχιση",
            pause_failed: "Ο agent δεν απαντά. Η παύση του backup δεν άλλαξε.",
            unreachable: "Ο διακομιστής backup δεν είναι προσβάσιμος",
            stopped: "Ο agent backup δεν εκτελείται",
            remind_unreachable: "Ο διακομιστής backup δεν απαντά εδώ και ώρες, δεν γίνεται κανένα backup. Ελέγξτε ότι ο διακομιστής και το container του εκτελούνται και ότι ο υπολογιστής τον φτάνει.",
            remind_stopped: "Ο agent backup δεν εκτελείται, δεν γίνεται κανένα backup. Επανεκκινήστε τον υπολογιστή. Αν δεν βοηθήσει, ξεκινήστε ως διαχειριστής την υπηρεσία Hangar Backup ή εγκαταστήστε ξανά τον agent.",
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
            paused: "Las copias de seguridad están en pausa",
            pause: "Pausar las copias de seguridad",
            pause_hour: "Durante una hora",
            pause_morning: "Hasta las 6 de la mañana",
            pause_open: "Hasta que yo reanude",
            resume: "Reanudar",
            pause_failed: "El agente no responde. La pausa de la copia no ha cambiado.",
            unreachable: "El servidor de copia de seguridad no está accesible",
            stopped: "El agente de copia de seguridad no está en marcha",
            remind_unreachable: "Tu servidor de copia de seguridad no responde desde hace horas y no se guarda nada. Comprueba que el servidor y su contenedor estén en marcha y que este equipo llegue a él.",
            remind_stopped: "El agente de copia de seguridad no está en marcha y no se guarda nada. Reinicia el equipo. Si no basta, inicia como administrador el servicio Hangar Backup o vuelve a instalar el agente.",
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
            paused: "Les sauvegardes sont en pause",
            pause: "Mettre les sauvegardes en pause",
            pause_hour: "Pendant une heure",
            pause_morning: "Jusqu'à 6 h du matin",
            pause_open: "Jusqu'à ce que je reprenne",
            resume: "Reprendre",
            pause_failed: "L'agent ne répond pas. La pause de la sauvegarde n'a pas changé.",
            unreachable: "Le serveur de sauvegarde est injoignable",
            stopped: "L'agent de sauvegarde ne fonctionne pas",
            remind_unreachable: "Ton serveur de sauvegarde ne répond plus depuis des heures, rien n'est sauvegardé. Vérifie que le serveur et son conteneur fonctionnent et que cet ordinateur peut le joindre.",
            remind_stopped: "L'agent de sauvegarde ne fonctionne pas, rien n'est sauvegardé. Redémarre l'ordinateur. Si cela ne suffit pas, lance le service Hangar Backup en administrateur ou réinstalle l'agent.",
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
            paused: "I backup sono in pausa",
            pause: "Metti in pausa i backup",
            pause_hour: "Per un'ora",
            pause_morning: "Fino alle 6 del mattino",
            pause_open: "Finché non riprendo",
            resume: "Riprendi",
            pause_failed: "L'agente non risponde. La pausa del backup non è cambiata.",
            unreachable: "Il server di backup non è raggiungibile",
            stopped: "L'agente di backup non è in esecuzione",
            remind_unreachable: "Il tuo server di backup non risponde da ore, non viene salvato nulla. Controlla che il server e il suo container siano in esecuzione e che questo computer lo raggiunga.",
            remind_stopped: "L'agente di backup non è in esecuzione, non viene salvato nulla. Riavvia il computer. Se non basta, avvia come amministratore il servizio Hangar Backup o reinstalla l'agente.",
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
            paused: "バックアップは一時停止中です",
            pause: "バックアップを一時停止",
            pause_hour: "1時間",
            pause_morning: "朝6時まで",
            pause_open: "再開するまで",
            resume: "再開",
            pause_failed: "エージェントが応答しません。一時停止は変更されていません。",
            unreachable: "バックアップサーバーに接続できません",
            stopped: "バックアップエージェントが動作していません",
            remind_unreachable: "バックアップサーバーが何時間も応答せず、何もバックアップされていません。サーバーとそのコンテナーが動作していること、このコンピューターから接続できることを確認してください。",
            remind_stopped: "バックアップエージェントが動作しておらず、何もバックアップされていません。コンピューターを再起動してください。直らない場合は、管理者として Hangar Backup サービスを開始するか、エージェントを再インストールしてください。",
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
            paused: "Backupy są wstrzymane",
            pause: "Wstrzymaj backupy",
            pause_hour: "Na godzinę",
            pause_morning: "Do 6 rano",
            pause_open: "Dopóki nie wznowię",
            resume: "Wznów",
            pause_failed: "Agent nie odpowiada. Wstrzymanie backupu się nie zmieniło.",
            unreachable: "Serwer backupu jest nieosiągalny",
            stopped: "Agent backupu nie działa",
            remind_unreachable: "Twój serwer backupu od kilku godzin nie odpowiada, nic nie jest zapisywane. Sprawdź, czy serwer i jego kontener działają i czy ten komputer może się z nim połączyć.",
            remind_stopped: "Agent backupu nie działa, nic nie jest zapisywane. Uruchom komputer ponownie. Jeśli to nie pomoże, uruchom jako administrator usługę Hangar Backup lub zainstaluj agenta ponownie.",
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
            paused: "As cópias de segurança estão em pausa",
            pause: "Pausar as cópias de segurança",
            pause_hour: "Durante uma hora",
            pause_morning: "Até às 6 da manhã",
            pause_open: "Até eu retomar",
            resume: "Retomar",
            pause_failed: "O agente não responde. A pausa da cópia de segurança não mudou.",
            unreachable: "O servidor de cópia de segurança não está acessível",
            stopped: "O agente de cópia de segurança não está em execução",
            remind_unreachable: "O teu servidor de cópia de segurança não responde há horas, nada está a ser guardado. Verifica se o servidor e o contentor estão em execução e se este computador o alcança.",
            remind_stopped: "O agente de cópia de segurança não está em execução, nada está a ser guardado. Reinicia o computador. Se não bastar, inicia como administrador o serviço Hangar Backup ou reinstala o agente.",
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
            paused: "Бэкапы приостановлены",
            pause: "Приостановить бэкапы",
            pause_hour: "На один час",
            pause_morning: "До 6 утра",
            pause_open: "Пока я не возобновлю",
            resume: "Возобновить",
            pause_failed: "Агент не отвечает. Приостановка бэкапа не изменилась.",
            unreachable: "Сервер бэкапа недоступен",
            stopped: "Агент бэкапа не запущен",
            remind_unreachable: "Сервер бэкапа не отвечает уже несколько часов, ничего не сохраняется. Проверьте, что сервер и его контейнер запущены и что этот компьютер может до него достучаться.",
            remind_stopped: "Агент бэкапа не запущен, ничего не сохраняется. Перезагрузите компьютер. Если не поможет, запустите от имени администратора службу Hangar Backup или установите агент заново.",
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
            paused: "Backup'lar duraklatıldı",
            pause: "Backup'ları duraklat",
            pause_hour: "Bir saatliğine",
            pause_morning: "Sabah 6'ya kadar",
            pause_open: "Ben devam ettirene kadar",
            resume: "Devam et",
            pause_failed: "Ajan yanıt vermiyor. Backup duraklatması değişmedi.",
            unreachable: "Backup sunucusuna ulaşılamıyor",
            stopped: "Backup ajanı çalışmıyor",
            remind_unreachable: "Backup sunucun saatlerdir yanıt vermiyor, hiçbir şey yedeklenmiyor. Sunucunun ve konteynerinin çalıştığını ve bu bilgisayarın ona ulaşabildiğini kontrol et.",
            remind_stopped: "Backup ajanı çalışmıyor, hiçbir şey yedeklenmiyor. Bilgisayarı yeniden başlat. İşe yaramazsa Hangar Backup hizmetini yönetici olarak başlat ya da ajanı yeniden kur.",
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
            paused: "备份已暂停",
            pause: "暂停备份",
            pause_hour: "一小时",
            pause_morning: "到早上 6 点",
            pause_open: "直到我继续",
            resume: "继续",
            pause_failed: "代理没有响应。备份暂停状态未改变。",
            unreachable: "无法连接备份服务器",
            stopped: "备份代理未运行",
            remind_unreachable: "备份服务器已数小时没有响应，没有任何内容被备份。请检查服务器及其容器是否在运行，以及本机能否连接到它。",
            remind_stopped: "备份代理未运行，没有任何内容被备份。请重新启动计算机。如果无效，请以管理员身份启动 Hangar Backup 服务，或重新安装代理。",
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
            assert_eq!(texts.line(status, held, false, None), told, "{status:?}");
            assert_eq!(
                texts.line(status, None, false, None),
                texts.of(status),
                "{status:?}"
            );
        }
        for (status, told) in [
            (Status::Idle, texts.idle),
            (Status::Saved, texts.paused),
            (Status::Missing, texts.paused),
            (Status::Running, texts.paused),
            (Status::Failed, texts.failed),
        ] {
            assert_eq!(texts.line(status, held, true, None), told, "{status:?}");
        }
    }

    #[test]
    fn a_lost_server_and_a_stopped_agent_are_named() {
        let texts = &ENGLISH;
        let server = Some(Outage::Server);
        for status in [Status::Saved, Status::Missing, Status::Failed] {
            assert_eq!(texts.line(status, None, false, server), texts.unreachable);
        }
        let running = texts.line(Status::Running, None, false, server);
        assert_eq!(running, texts.running);
        let paused = texts.line(Status::Saved, None, true, server);
        assert_eq!(paused, texts.paused);
        let stopped = texts.line(Status::Idle, None, false, Some(Outage::Agent));
        assert_eq!(stopped, texts.stopped);
        // What a balloon of Windows holds, and its tooltip.
        let languages = LANGUAGES.iter().map(|(language, _)| *language);
        for tag in languages.chain(["en"]) {
            let texts = Texts::for_language(tag);
            for outage in [Outage::Agent, Outage::Server] {
                let notice = texts.remind_outage(outage);
                assert!(notice.encode_utf16().count() <= 255, "{tag}: {notice}");
                let line = texts.line(Status::Idle, None, false, Some(outage));
                assert!(line.encode_utf16().count() <= 100, "{tag}: {line}");
            }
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
                texts.paused,
                texts.pause,
                texts.pause_failed,
                texts.unreachable,
                texts.stopped,
                texts.remind_unreachable,
                texts.remind_stopped,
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
