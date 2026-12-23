//! What the notices say, in the languages of the web interface and with its words.

use hangar_backup_protocol::watch::NoticeEvent;

/// One kind of trouble. The device and the job stand in a line of their own.
pub struct Words {
    pub wrong: &'static str,
    pub over: &'static str,
    /// What to do about it. `{days}` is the setting.
    pub hint: &'static str,
}

pub struct Texts {
    pub device: &'static str,
    pub job: &'static str,
    pub trial: &'static str,
    pub trial_text: &'static str,
    failed: Words,
    gaps: Words,
    overdue: Words,
    changed: Words,
    damaged: Words,
    copy: Words,
    disk: Words,
}

impl Texts {
    /// `None` for a language there is no text in.
    pub fn of(language: &str) -> Option<&'static Self> {
        LANGUAGES
            .iter()
            .find(|(code, _)| *code == language)
            .map(|(_, texts)| texts)
    }

    pub fn words(&self, event: NoticeEvent) -> &Words {
        match event {
            NoticeEvent::BackupFailed => &self.failed,
            NoticeEvent::BackupGaps => &self.gaps,
            NoticeEvent::BackupOverdue => &self.overdue,
            NoticeEvent::MassChange => &self.changed,
            NoticeEvent::StoreDamaged => &self.damaged,
            NoticeEvent::CopyFailed => &self.copy,
            NoticeEvent::DiskLow => &self.disk,
        }
    }
}

static LANGUAGES: [(&str, Texts); 12] = [
    ("de", DE),
    ("el", EL),
    ("en", EN),
    ("es", ES),
    ("fr", FR),
    ("it", IT),
    ("ja", JA),
    ("pl", PL),
    ("pt", PT),
    ("ru", RU),
    ("tr", TR),
    ("zh", ZH),
];

const EN: Texts = Texts {
    device: "Computer",
    job: "Backup job",
    trial: "Test notice",
    trial_text: "Notices from your Hangar Backup server arrive here.",
    failed: Words {
        wrong: "A backup failed",
        over: "The backup works again",
        hint: "Open the run in the web interface to see the reason.",
    },
    gaps: Words {
        wrong: "Files are missing from a backup",
        over: "The backup is complete again",
        hint: "The backup can be restored, but some files could not be read. Open the run in the web interface to see which.",
    },
    overdue: Words {
        wrong: "There has been no good backup for more than {days} days",
        over: "There is a new backup again",
        hint: "Check whether the computer is switched on and reaches the server.",
    },
    changed: Words {
        wrong: "Unusually many files have changed",
        over: "The alarm about changed files has been dismissed",
        hint: "Was that you? If not, malware may be encrypting files. Until you answer in the web interface, no older backup of this job is deleted.",
    },
    damaged: Words {
        wrong: "Stored data is damaged",
        over: "Stored data is sound again",
        hint: "The web interface shows which backups are affected. Check the server's disk.",
    },
    copy: Words {
        wrong: "The second copy failed",
        over: "The second copy works again",
        hint: "The settings in the web interface show the reason.",
    },
    disk: Words {
        wrong: "Storage space is running low",
        over: "There is enough storage space again",
        hint: "Without space the server takes no more backups. Free some space or keep fewer backups.",
    },
};

const DE: Texts = Texts {
    device: "Computer",
    job: "Backup-Auftrag",
    trial: "Testnachricht",
    trial_text: "Hier kommen die Nachrichten deines Hangar-Backup-Servers an.",
    failed: Words {
        wrong: "Ein Backup ist fehlgeschlagen",
        over: "Das Backup klappt wieder",
        hint: "Den Grund siehst du in der Weboberfläche, wenn du den Lauf öffnest.",
    },
    gaps: Words {
        wrong: "Bei einem Backup fehlen Dateien",
        over: "Das Backup ist wieder vollständig",
        hint: "Das Backup lässt sich wiederherstellen, aber einige Dateien waren nicht lesbar. Welche, siehst du in der Weboberfläche, wenn du den Lauf öffnest.",
    },
    overdue: Words {
        wrong: "Seit mehr als {days} Tagen gibt es kein gutes Backup",
        over: "Es gibt wieder ein neues Backup",
        hint: "Prüfe, ob der Computer eingeschaltet ist und den Server erreicht.",
    },
    changed: Words {
        wrong: "Ungewöhnlich viele Dateien sind geändert",
        over: "Der Alarm wegen geänderter Dateien ist beantwortet",
        hint: "Warst du das? Wenn nicht, verschlüsselt vielleicht Schadsoftware deine Dateien. Bis du in der Weboberfläche antwortest, wird kein älteres Backup dieses Auftrags gelöscht.",
    },
    damaged: Words {
        wrong: "Gespeicherte Daten sind beschädigt",
        over: "Die gespeicherten Daten sind wieder in Ordnung",
        hint: "Die Weboberfläche zeigt, welche Backups betroffen sind. Prüfe die Festplatte des Servers.",
    },
    copy: Words {
        wrong: "Die zweite Kopie ist fehlgeschlagen",
        over: "Die zweite Kopie klappt wieder",
        hint: "Den Grund zeigen die Einstellungen in der Weboberfläche.",
    },
    disk: Words {
        wrong: "Der Speicherplatz wird knapp",
        over: "Es ist wieder genug Speicherplatz frei",
        hint: "Ohne Platz nimmt der Server keine Backups mehr an. Schaffe Platz oder behalte weniger Backups.",
    },
};

const EL: Texts = Texts {
    device: "Υπολογιστής",
    job: "Εργασία",
    trial: "Δοκιμαστική ειδοποίηση",
    trial_text: "Εδώ φτάνουν οι ειδοποιήσεις του διακομιστή Hangar Backup σου.",
    failed: Words {
        wrong: "Ένα αντίγραφο ασφαλείας απέτυχε",
        over: "Το αντίγραφο ασφαλείας λειτουργεί ξανά",
        hint: "Άνοιξε την εκτέλεση στη διεπαφή ιστού για να δεις την αιτία.",
    },
    gaps: Words {
        wrong: "Λείπουν αρχεία από ένα αντίγραφο ασφαλείας",
        over: "Το αντίγραφο ασφαλείας είναι ξανά πλήρες",
        hint: "Το αντίγραφο μπορεί να επαναφερθεί, αλλά ορισμένα αρχεία δεν διαβάστηκαν. Άνοιξε την εκτέλεση στη διεπαφή ιστού για να δεις ποια.",
    },
    overdue: Words {
        wrong: "Εδώ και πάνω από {days} ημέρες δεν υπάρχει καλό αντίγραφο ασφαλείας",
        over: "Υπάρχει ξανά νέο αντίγραφο ασφαλείας",
        hint: "Έλεγξε αν ο υπολογιστής είναι ανοιχτός και φτάνει στον διακομιστή.",
    },
    changed: Words {
        wrong: "Άλλαξαν ασυνήθιστα πολλά αρχεία",
        over: "Ο συναγερμός για τα αλλαγμένα αρχεία απαντήθηκε",
        hint: "Το έκανες εσύ; Αν όχι, ίσως κακόβουλο λογισμικό κρυπτογραφεί αρχεία. Μέχρι να απαντήσεις στη διεπαφή ιστού, δεν διαγράφεται κανένα παλαιότερο αντίγραφο αυτής της εργασίας.",
    },
    damaged: Words {
        wrong: "Αποθηκευμένα δεδομένα έχουν καταστραφεί",
        over: "Τα αποθηκευμένα δεδομένα είναι ξανά εντάξει",
        hint: "Η διεπαφή ιστού δείχνει ποια αντίγραφα επηρεάζονται. Έλεγξε τον δίσκο του διακομιστή.",
    },
    copy: Words {
        wrong: "Το δεύτερο αντίγραφο απέτυχε",
        over: "Το δεύτερο αντίγραφο λειτουργεί ξανά",
        hint: "Οι ρυθμίσεις στη διεπαφή ιστού δείχνουν την αιτία.",
    },
    disk: Words {
        wrong: "Ο χώρος αποθήκευσης τελειώνει",
        over: "Υπάρχει ξανά αρκετός χώρος αποθήκευσης",
        hint: "Χωρίς χώρο ο διακομιστής δεν δέχεται άλλα αντίγραφα. Ελευθέρωσε χώρο ή κράτα λιγότερα αντίγραφα.",
    },
};

const ES: Texts = Texts {
    device: "Equipo",
    job: "Tarea",
    trial: "Aviso de prueba",
    trial_text: "Aquí llegan los avisos de tu servidor Hangar Backup.",
    failed: Words {
        wrong: "Una copia de seguridad ha fallado",
        over: "La copia de seguridad vuelve a funcionar",
        hint: "Abre la ejecución en la interfaz web para ver el motivo.",
    },
    gaps: Words {
        wrong: "Faltan archivos en una copia de seguridad",
        over: "La copia de seguridad vuelve a estar completa",
        hint: "La copia se puede restaurar, pero algunos archivos no se pudieron leer. Abre la ejecución en la interfaz web para ver cuáles.",
    },
    overdue: Words {
        wrong: "Hace más de {days} días que no hay una buena copia de seguridad",
        over: "Vuelve a haber una copia de seguridad nueva",
        hint: "Comprueba si el equipo está encendido y llega al servidor.",
    },
    changed: Words {
        wrong: "Han cambiado más archivos de lo normal",
        over: "La alarma por archivos cambiados está respondida",
        hint: "¿Has sido tú? Si no, puede que un programa malicioso esté cifrando archivos. Hasta que respondas en la interfaz web, no se elimina ninguna copia anterior de esta tarea.",
    },
    damaged: Words {
        wrong: "Hay datos guardados dañados",
        over: "Los datos guardados vuelven a estar bien",
        hint: "La interfaz web muestra qué copias están afectadas. Comprueba el disco del servidor.",
    },
    copy: Words {
        wrong: "La segunda copia ha fallado",
        over: "La segunda copia vuelve a funcionar",
        hint: "Los ajustes de la interfaz web muestran el motivo.",
    },
    disk: Words {
        wrong: "Queda poco espacio de almacenamiento",
        over: "Vuelve a haber espacio suficiente",
        hint: "Sin espacio, el servidor no acepta más copias. Libera espacio o conserva menos copias.",
    },
};

const FR: Texts = Texts {
    device: "Ordinateur",
    job: "Tâche",
    trial: "Notification de test",
    trial_text: "Les notifications de ton serveur Hangar Backup arrivent ici.",
    failed: Words {
        wrong: "Une sauvegarde a échoué",
        over: "La sauvegarde fonctionne de nouveau",
        hint: "Ouvre l'exécution dans l'interface web pour voir la raison.",
    },
    gaps: Words {
        wrong: "Il manque des fichiers dans une sauvegarde",
        over: "La sauvegarde est de nouveau complète",
        hint: "La sauvegarde peut être restaurée, mais certains fichiers n'ont pas pu être lus. Ouvre l'exécution dans l'interface web pour voir lesquels.",
    },
    overdue: Words {
        wrong: "Aucune bonne sauvegarde depuis plus de {days} jours",
        over: "Il y a de nouveau une sauvegarde récente",
        hint: "Vérifie que l'ordinateur est allumé et qu'il atteint le serveur.",
    },
    changed: Words {
        wrong: "Un nombre inhabituel de fichiers a changé",
        over: "L'alarme sur les fichiers modifiés a reçu une réponse",
        hint: "C'était toi ? Sinon, un logiciel malveillant chiffre peut-être des fichiers. Tant que tu ne réponds pas dans l'interface web, aucune sauvegarde plus ancienne de cette tâche n'est supprimée.",
    },
    damaged: Words {
        wrong: "Des données enregistrées sont endommagées",
        over: "Les données enregistrées sont de nouveau intactes",
        hint: "L'interface web montre quelles sauvegardes sont touchées. Vérifie le disque du serveur.",
    },
    copy: Words {
        wrong: "La deuxième copie a échoué",
        over: "La deuxième copie fonctionne de nouveau",
        hint: "Les réglages de l'interface web indiquent la raison.",
    },
    disk: Words {
        wrong: "L'espace de stockage devient insuffisant",
        over: "Il y a de nouveau assez d'espace de stockage",
        hint: "Sans espace, le serveur n'accepte plus de sauvegardes. Libère de l'espace ou conserve moins de sauvegardes.",
    },
};

const IT: Texts = Texts {
    device: "Computer",
    job: "Attività",
    trial: "Notifica di prova",
    trial_text: "Qui arrivano le notifiche del tuo server Hangar Backup.",
    failed: Words {
        wrong: "Un backup non è riuscito",
        over: "Il backup funziona di nuovo",
        hint: "Apri l'esecuzione nell'interfaccia web per vedere il motivo.",
    },
    gaps: Words {
        wrong: "In un backup mancano dei file",
        over: "Il backup è di nuovo completo",
        hint: "Il backup si può ripristinare, ma alcuni file non erano leggibili. Apri l'esecuzione nell'interfaccia web per vedere quali.",
    },
    overdue: Words {
        wrong: "Da più di {days} giorni non c'è un backup riuscito",
        over: "C'è di nuovo un backup recente",
        hint: "Controlla che il computer sia acceso e raggiunga il server.",
    },
    changed: Words {
        wrong: "Sono cambiati più file del solito",
        over: "L'allarme sui file cambiati ha avuto risposta",
        hint: "Sei stato tu? Se no, forse un malware sta cifrando i file. Finché non rispondi nell'interfaccia web, nessun backup precedente di questa attività viene eliminato.",
    },
    damaged: Words {
        wrong: "Alcuni dati salvati sono danneggiati",
        over: "I dati salvati sono di nuovo integri",
        hint: "L'interfaccia web mostra quali backup sono interessati. Controlla il disco del server.",
    },
    copy: Words {
        wrong: "La seconda copia non è riuscita",
        over: "La seconda copia funziona di nuovo",
        hint: "Le impostazioni nell'interfaccia web mostrano il motivo.",
    },
    disk: Words {
        wrong: "Lo spazio di archiviazione sta finendo",
        over: "C'è di nuovo spazio sufficiente",
        hint: "Senza spazio il server non accetta altri backup. Libera spazio o conserva meno backup.",
    },
};

const JA: Texts = Texts {
    device: "コンピューター",
    job: "ジョブ",
    trial: "テスト通知",
    trial_text: "Hangar Backup サーバーからの通知はここに届きます。",
    failed: Words {
        wrong: "バックアップに失敗しました",
        over: "バックアップが再び正常に動作しています",
        hint: "理由を確認するには、ウェブ画面でその実行を開いてください。",
    },
    gaps: Words {
        wrong: "バックアップに含まれていないファイルがあります",
        over: "バックアップは再び完全です",
        hint: "このバックアップは復元できますが、読み取れなかったファイルがあります。どのファイルかは、ウェブ画面でその実行を開くと確認できます。",
    },
    overdue: Words {
        wrong: "{days} 日を超えて正常なバックアップがありません",
        over: "新しいバックアップが作成されました",
        hint: "コンピューターの電源が入っていて、サーバーに接続できるか確認してください。",
    },
    changed: Words {
        wrong: "通常より多くのファイルが変更されました",
        over: "ファイル変更の警告は確認されました",
        hint: "ご自身で変更しましたか。そうでない場合は、マルウェアがファイルを暗号化している可能性があります。ウェブ画面で回答するまで、このジョブの古いバックアップは削除されません。",
    },
    damaged: Words {
        wrong: "保存されたデータが破損しています",
        over: "保存されたデータは再び正常です",
        hint: "影響のあるバックアップはウェブ画面に表示されます。サーバーのディスクを確認してください。",
    },
    copy: Words {
        wrong: "2 つ目のコピーに失敗しました",
        over: "2 つ目のコピーが再び正常に動作しています",
        hint: "理由はウェブ画面の設定に表示されます。",
    },
    disk: Words {
        wrong: "空き容量が少なくなっています",
        over: "空き容量は再び十分です",
        hint: "空き容量がなくなると、サーバーはバックアップを受け付けません。容量を空けるか、残すバックアップを減らしてください。",
    },
};

const PL: Texts = Texts {
    device: "Komputer",
    job: "Zadanie",
    trial: "Powiadomienie testowe",
    trial_text: "Tutaj przychodzą powiadomienia z twojego serwera Hangar Backup.",
    failed: Words {
        wrong: "Kopia zapasowa się nie powiodła",
        over: "Kopia zapasowa znów działa",
        hint: "Otwórz przebieg w interfejsie WWW, aby zobaczyć przyczynę.",
    },
    gaps: Words {
        wrong: "W kopii zapasowej brakuje plików",
        over: "Kopia zapasowa znów jest kompletna",
        hint: "Kopię można przywrócić, ale niektórych plików nie dało się odczytać. Otwórz przebieg w interfejsie WWW, aby zobaczyć których.",
    },
    overdue: Words {
        wrong: "Od ponad {days} dni nie ma dobrej kopii zapasowej",
        over: "Znów jest nowa kopia zapasowa",
        hint: "Sprawdź, czy komputer jest włączony i łączy się z serwerem.",
    },
    changed: Words {
        wrong: "Zmieniło się wyjątkowo dużo plików",
        over: "Na alarm o zmienionych plikach już odpowiedziano",
        hint: "Czy to twoje zmiany? Jeśli nie, być może złośliwe oprogramowanie szyfruje pliki. Dopóki nie odpowiesz w interfejsie WWW, żadna starsza kopia tego zadania nie zostanie usunięta.",
    },
    damaged: Words {
        wrong: "Zapisane dane są uszkodzone",
        over: "Zapisane dane są znów w porządku",
        hint: "Interfejs WWW pokazuje, których kopii to dotyczy. Sprawdź dysk serwera.",
    },
    copy: Words {
        wrong: "Druga kopia się nie powiodła",
        over: "Druga kopia znów działa",
        hint: "Przyczynę pokazują ustawienia w interfejsie WWW.",
    },
    disk: Words {
        wrong: "Kończy się miejsce na dysku",
        over: "Znów jest dość miejsca na dysku",
        hint: "Bez miejsca serwer nie przyjmuje kolejnych kopii. Zwolnij miejsce albo przechowuj mniej kopii.",
    },
};

const PT: Texts = Texts {
    device: "Computador",
    job: "Tarefa",
    trial: "Notificação de teste",
    trial_text: "As notificações do teu servidor Hangar Backup chegam aqui.",
    failed: Words {
        wrong: "Uma cópia de segurança falhou",
        over: "A cópia de segurança volta a funcionar",
        hint: "Abre a execução na interface web para veres o motivo.",
    },
    gaps: Words {
        wrong: "Faltam ficheiros numa cópia de segurança",
        over: "A cópia de segurança está de novo completa",
        hint: "A cópia pode ser restaurada, mas não foi possível ler alguns ficheiros. Abre a execução na interface web para veres quais.",
    },
    overdue: Words {
        wrong: "Há mais de {days} dias que não há uma boa cópia de segurança",
        over: "Há de novo uma cópia de segurança recente",
        hint: "Verifica se o computador está ligado e chega ao servidor.",
    },
    changed: Words {
        wrong: "Mudaram mais ficheiros do que o habitual",
        over: "O alarme sobre ficheiros alterados foi respondido",
        hint: "Foste tu? Se não, um programa malicioso pode estar a cifrar ficheiros. Enquanto não responderes na interface web, nenhuma cópia anterior desta tarefa é eliminada.",
    },
    damaged: Words {
        wrong: "Há dados guardados danificados",
        over: "Os dados guardados estão de novo em ordem",
        hint: "A interface web mostra que cópias são afetadas. Verifica o disco do servidor.",
    },
    copy: Words {
        wrong: "A segunda cópia falhou",
        over: "A segunda cópia volta a funcionar",
        hint: "As definições na interface web mostram o motivo.",
    },
    disk: Words {
        wrong: "O espaço de armazenamento está a acabar",
        over: "Há de novo espaço de armazenamento suficiente",
        hint: "Sem espaço, o servidor não aceita mais cópias. Liberta espaço ou guarda menos cópias.",
    },
};

const RU: Texts = Texts {
    device: "Компьютер",
    job: "Задание",
    trial: "Пробное уведомление",
    trial_text: "Сюда приходят уведомления твоего сервера Hangar Backup.",
    failed: Words {
        wrong: "Не удалось создать резервную копию",
        over: "Резервное копирование снова работает",
        hint: "Открой этот запуск в веб-интерфейсе, чтобы увидеть причину.",
    },
    gaps: Words {
        wrong: "В резервной копии не хватает файлов",
        over: "Резервная копия снова полная",
        hint: "Копию можно восстановить, но некоторые файлы не удалось прочитать. Открой этот запуск в веб-интерфейсе, чтобы увидеть какие.",
    },
    overdue: Words {
        wrong: "Уже больше {days} дн. нет хорошей резервной копии",
        over: "Снова есть новая резервная копия",
        hint: "Проверь, включён ли компьютер и видит ли он сервер.",
    },
    changed: Words {
        wrong: "Изменилось необычно много файлов",
        over: "На предупреждение об изменённых файлах ответили",
        hint: "Это сделал ты? Если нет, возможно, вредоносная программа шифрует файлы. Пока ты не ответишь в веб-интерфейсе, старые копии этого задания не удаляются.",
    },
    damaged: Words {
        wrong: "Сохранённые данные повреждены",
        over: "Сохранённые данные снова в порядке",
        hint: "Веб-интерфейс показывает, какие копии затронуты. Проверь диск сервера.",
    },
    copy: Words {
        wrong: "Не удалось создать вторую копию",
        over: "Вторая копия снова работает",
        hint: "Причина указана в настройках веб-интерфейса.",
    },
    disk: Words {
        wrong: "Заканчивается место на диске",
        over: "Места на диске снова достаточно",
        hint: "Без свободного места сервер не принимает новые копии. Освободи место или храни меньше копий.",
    },
};

const TR: Texts = Texts {
    device: "Bilgisayar",
    job: "Görev",
    trial: "Deneme bildirimi",
    trial_text: "Hangar Backup sunucunun bildirimleri buraya gelir.",
    failed: Words {
        wrong: "Bir yedekleme başarısız oldu",
        over: "Yedekleme yeniden çalışıyor",
        hint: "Nedenini görmek için web arayüzünde bu çalıştırmayı aç.",
    },
    gaps: Words {
        wrong: "Bir yedekte dosyalar eksik",
        over: "Yedek yeniden eksiksiz",
        hint: "Yedek geri yüklenebilir, ama bazı dosyalar okunamadı. Hangileri olduğunu görmek için web arayüzünde bu çalıştırmayı aç.",
    },
    overdue: Words {
        wrong: "{days} günden uzun süredir iyi bir yedek yok",
        over: "Yeniden yeni bir yedek var",
        hint: "Bilgisayarın açık olduğunu ve sunucuya ulaştığını kontrol et.",
    },
    changed: Words {
        wrong: "Alışılmadık kadar çok dosya değişti",
        over: "Değişen dosyalarla ilgili uyarı yanıtlandı",
        hint: "Bunu sen mi yaptın? Değilse kötü amaçlı bir yazılım dosyaları şifreliyor olabilir. Web arayüzünde yanıt verene kadar bu görevin eski yedekleri silinmez.",
    },
    damaged: Words {
        wrong: "Saklanan veriler hasarlı",
        over: "Saklanan veriler yeniden sağlam",
        hint: "Web arayüzü hangi yedeklerin etkilendiğini gösterir. Sunucunun diskini kontrol et.",
    },
    copy: Words {
        wrong: "İkinci kopya başarısız oldu",
        over: "İkinci kopya yeniden çalışıyor",
        hint: "Nedeni web arayüzündeki ayarlarda yazar.",
    },
    disk: Words {
        wrong: "Depolama alanı azalıyor",
        over: "Yeniden yeterli depolama alanı var",
        hint: "Alan kalmazsa sunucu yeni yedek kabul etmez. Alan aç ya da daha az yedek sakla.",
    },
};

const ZH: Texts = Texts {
    device: "电脑",
    job: "任务",
    trial: "测试通知",
    trial_text: "你的 Hangar Backup 服务器的通知会发送到这里。",
    failed: Words {
        wrong: "备份失败",
        over: "备份已恢复正常",
        hint: "请在网页界面中打开该次运行查看原因。",
    },
    gaps: Words {
        wrong: "备份中缺少文件",
        over: "备份重新完整",
        hint: "该备份可以恢复，但有些文件无法读取。请在网页界面中打开该次运行查看是哪些文件。",
    },
    overdue: Words {
        wrong: "已超过 {days} 天没有成功的备份",
        over: "又有新的备份了",
        hint: "请检查电脑是否开机并能连接到服务器。",
    },
    changed: Words {
        wrong: "有异常多的文件发生变化",
        over: "关于文件变化的警报已处理",
        hint: "是你做的更改吗？如果不是，可能有恶意软件正在加密文件。在你于网页界面中回应之前，不会删除此任务的旧备份。",
    },
    damaged: Words {
        wrong: "已存储的数据损坏",
        over: "已存储的数据恢复完好",
        hint: "网页界面会显示受影响的备份。请检查服务器的硬盘。",
    },
    copy: Words {
        wrong: "第二份副本失败",
        over: "第二份副本已恢复正常",
        hint: "原因请查看网页界面中的设置。",
    },
    disk: Words {
        wrong: "存储空间不足",
        over: "存储空间重新充足",
        hint: "没有空间时，服务器不再接受备份。请释放空间或保留更少的备份。",
    },
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_says_everything() {
        for (code, texts) in &LANGUAGES {
            assert!(std::ptr::eq(Texts::of(code).unwrap(), texts));
            let kinds = [
                &texts.failed,
                &texts.gaps,
                &texts.overdue,
                &texts.changed,
                &texts.damaged,
                &texts.copy,
                &texts.disk,
            ];
            for (index, words) in kinds.iter().enumerate() {
                assert_ne!(words.wrong, words.over, "{code}");
                assert_eq!(words.wrong.contains("{days}"), index == 2, "{code}");
                assert!(!words.over.contains('{') && !words.hint.contains('{'));
            }
            let own = [texts.device, texts.job, texts.trial, texts.trial_text];
            let all = kinds
                .iter()
                .flat_map(|words| [words.wrong, words.over, words.hint]);
            for text in all.chain(own) {
                let dash = |c: char| ('\u{2012}'..='\u{2015}').contains(&c);
                assert!(!text.is_empty() && !text.contains(dash), "{code}: {text}");
            }
        }
        assert!(Texts::of("xx").is_none());
    }
}
