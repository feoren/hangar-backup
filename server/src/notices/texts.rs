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
    pub member: &'static str,
    pub trial: &'static str,
    pub trial_text: &'static str,
    failed: Words,
    gaps: Words,
    /// The same event when every file is in the backup.
    warned: Words,
    overdue: Words,
    changed: Words,
    damaged: Words,
    copy: Words,
    disk: Words,
    tried: Words,
    /// The same event when the device could not even try.
    untried: Words,
    quota: Words,
    /// A folder without files.
    emptied: Words,
    /// Nothing new for weeks.
    still: Words,
    /// Of the server itself.
    newer: Words,
    drill: Words,
    lowering: Words,
    jumped: Words,
    raised: Words,
    /// A rescue code was made.
    code: Words,
    used: Words,
    /// Codes behind a right password.
    guessed: Words,
    joined: Words,
    deleted: Words,
    /// The second copy.
    weakened: Words,
    /// A job or a computer.
    less: Words,
    unlocked: Words,
    /// A new computer.
    connected: Words,
    trials_off: Words,
    passkey_added: Words,
    /// A link to a file or folder.
    shared: Words,
    silenced: Words,
    /// Instead of the hint when a job is overdue because its device is paused.
    pub paused: &'static str,
    pub report: ReportWords,
}

/// The words of the weekly report. Numbers and times stand behind them, so none has to be bent.
pub struct ReportWords {
    pub title: &'static str,
    pub week: &'static str,
    pub good: &'static str,
    pub gaps: &'static str,
    pub failed: &'static str,
    pub newest: &'static str,
    pub never: &'static str,
    pub overdue: &'static str,
    pub paused: &'static str,
    pub stored: &'static str,
    pub grown: &'static str,
    pub checked: &'static str,
    pub copied: &'static str,
    pub off: &'static str,
    /// Whether a decimal comma is used.
    pub comma: bool,
}

impl Texts {
    /// `None` for a language there is no text in.
    pub fn of(language: &str) -> Option<&'static Self> {
        LANGUAGES
            .iter()
            .find(|(code, _)| *code == language)
            .map(|(_, texts)| texts)
    }

    /// `milder`: the event in its other words.
    pub fn words(&self, event: NoticeEvent, milder: bool) -> &Words {
        match event {
            NoticeEvent::BackupFailed => &self.failed,
            NoticeEvent::BackupGaps if milder => &self.warned,
            NoticeEvent::BackupGaps => &self.gaps,
            NoticeEvent::BackupOverdue => &self.overdue,
            NoticeEvent::MassChange => &self.changed,
            NoticeEvent::StoreDamaged => &self.damaged,
            NoticeEvent::CopyFailed => &self.copy,
            NoticeEvent::DiskLow => &self.disk,
            // The report has words of its own, see [`ReportWords`].
            NoticeEvent::QuotaNear | NoticeEvent::Weekly => &self.quota,
            NoticeEvent::FolderEmpty => &self.emptied,
            NoticeEvent::NothingNew => &self.still,
            NoticeEvent::ServerUpdate => &self.newer,
            NoticeEvent::DrillDue => &self.drill,
            NoticeEvent::LockLowering => &self.lowering,
            NoticeEvent::ClockJumped => &self.jumped,
            NoticeEvent::LockRaised => &self.raised,
            NoticeEvent::RescueCode => &self.code,
            NoticeEvent::RescueUsed => &self.used,
            NoticeEvent::PasswordKnown => &self.guessed,
            NoticeEvent::MemberAdded => &self.joined,
            NoticeEvent::BackupsDeleted => &self.deleted,
            NoticeEvent::CopyWeakened => &self.weakened,
            NoticeEvent::BackupsWeakened => &self.less,
            NoticeEvent::MemberAccess => &self.unlocked,
            NoticeEvent::DeviceAdded => &self.connected,
            NoticeEvent::TrialsOff => &self.trials_off,
            NoticeEvent::PasskeyAdded => &self.passkey_added,
            NoticeEvent::ShareCreated => &self.shared,
            NoticeEvent::NoticesChanged => &self.silenced,
            NoticeEvent::TrialFailed if milder => &self.untried,
            NoticeEvent::TrialFailed => &self.tried,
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
    member: "User",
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
    warned: Words {
        wrong: "A backup ended with a warning",
        over: "The backup ends without warnings again",
        hint: "Every file is in the backup. But the program after it failed, or a file changed while it was read. Open the run in the web interface to see which.",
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
    tried: Words {
        wrong: "A restore test failed",
        over: "The restore test works again",
        hint: "A few files of the newest backup did not come back as they were backed up. The job in the web interface shows why. Make a new backup and try again.",
    },
    untried: Words {
        wrong: "A restore test could not be made three times in a row",
        over: "Restore tests are possible again",
        hint: "Whether the newest backup comes back could not be checked. That does not mean it is damaged. The job in the web interface shows why, such as too little free space on the computer.",
    },
    quota: Words {
        wrong: "The backups of a computer need at least 80 % of its storage limit",
        over: "The backups of the computer are clearly below its storage limit again",
        hint: "At the limit no new backup of this computer begins. Raise the limit or delete backups you do not need.",
    },
    emptied: Words {
        wrong: "A folder of a job is empty: it had files in the backup before and has none now",
        over: "The folder has files again, or the warning was dismissed",
        hint: "See whether its files were moved or a drive is missing. Older backups still have them until they are deleted by the retention.",
    },
    still: Words {
        wrong: "A job has found nothing new for weeks, although there used to be something nearly every time",
        over: "The job found something new again, or the warning was dismissed",
        hint: "Check whether you save your files in another folder by now, and add it to the job.",
    },
    newer: Words {
        wrong: "There is a newer version of the server",
        over: "The server is up to date",
        hint: "The web interface shows the version and the commands to update. Nothing is updated by itself.",
    },
    drill: Words {
        wrong: "The emergency drill is due",
        over: "The emergency drill is done",
        hint: "Go through its five steps in the web interface. It takes a few minutes and shows whether everything is at hand when you need it.",
    },
    lowering: Words {
        wrong: "Somebody asked for a shorter lock period for the backups",
        over: "The shorter lock period is in force or was withdrawn",
        hint: "If that was not you, withdraw it in the settings of the web interface and change your password. Until the present period is over, no backup can be deleted earlier.",
    },
    jumped: Words {
        wrong: "The clock of the server jumped by more than a day",
        over: "The clock of the server runs evenly again",
        hint: "Check the date and time of the server. The lock period does not go by that clock, but schedules and the times of the backups do.",
    },
    raised: Words {
        wrong: "Somebody made the lock period for the backups longer",
        over: "The longer lock period is in force",
        hint: "If that was not you, change your password. The longer period holds at once: until it is over, nobody can delete a backup earlier, not even you.",
    },
    code: Words {
        wrong: "Somebody created a code for the rescue stick of a computer",
        over: "The code for the rescue stick of the computer is no longer valid",
        hint: "With this code a rescue stick can read every image of the computer. If that was not you, change your password: that ends the access at once.",
    },
    used: Words {
        wrong: "A rescue stick used the code",
        over: "The rescue stick's access has ended",
        hint: "From now on it can read every image of the computer, for 7 days at most. If it reads nothing for 24 hours, its access ends. Its address is under “Activity” in the web interface. If that was not you, change your password: that ends the access at once.",
    },
    guessed: Words {
        wrong: "Somebody knows a password and guesses the code of the second step",
        over: "The password is known to nobody else any more",
        hint: "The password was right, several codes after it were wrong. If that was not you, set a new password now. Further attempts have to wait longer and longer.",
    },
    joined: Words {
        wrong: "A user was added or invited again",
        over: "The user was removed",
        hint: "Whoever has the invite link can see the computers shared with this user. If that was not you, remove the user under “Users” and change your password.",
    },
    deleted: Words {
        wrong: "Backups were deleted in the web interface",
        over: "The backups are there again",
        hint: "If that was not you, change your password and look at “Activity” to see what else happened. The second copy keeps deleted backups for the days set there.",
    },
    weakened: Words {
        wrong: "The protection by the second copy was reduced",
        over: "The second copy protects as before",
        hint: "It got another place, was turned off, or keeps deleted backups for fewer days. Fewer days hold only once the days of before are over. If that was not you, set it back in the settings of the web interface and change your password.",
    },
    less: Words {
        wrong: "A computer is backed up less well than before",
        over: "The computer is backed up as before",
        hint: "A job keeps fewer backups, holds fewer files, runs much less often, lost or changed a program that runs with it, or was turned off, or the access of a computer was ended. If that was not you, set it back in the web interface and change your password.",
    },
    unlocked: Words {
        wrong: "A user was unlocked or needs no code any more",
        over: "The user is locked again",
        hint: "Somebody signed in as the admin unlocked the user or removed the second step of their sign-in. If that was not you, lock the user under “Users” and change your password.",
    },
    connected: Words {
        wrong: "A new computer was connected",
        over: "The computer was removed",
        hint: "Whoever holds it can back up to this server and fill its storage, but does not see the backups of other computers. If that was not you, delete the computer in the web interface and change your password.",
    },
    trials_off: Words {
        wrong: "The regular restore tests were turned off",
        over: "The regular restore tests are on again",
        hint: "Whether the backups come back is no longer checked by itself. If that was not you, turn the tests on again in the settings of the web interface and change your password.",
    },
    passkey_added: Words {
        wrong: "A passkey was added",
        over: "A passkey was added",
        hint: "From now on it signs in without a password. If that was not you or the person named here, change the password: that removes every passkey. For a user, send a new invite.",
    },
    shared: Words {
        wrong: "A link to a file or folder was created",
        over: "A link to a file or folder was created",
        hint: "Whoever has the link gets that file or folder without an account. If that was not you, end the link in the settings under Shared links and change the password.",
    },
    silenced: Words {
        wrong: "The settings of the notices were changed",
        over: "The settings of the notices stay as they are",
        hint: "This channel may get no more notices, or only some of them. If that was not you, check the notices and the lock period in the settings of the web interface and change your password.",
    },
    paused: "The backups of this computer are paused. Until you go on with them in the web interface or at the computer, there will be no new one.",
    report: ReportWords {
        title: "Weekly backup report",
        week: "Backups of the last 7 days",
        good: "Good",
        gaps: "With gaps",
        failed: "Failed",
        newest: "Newest backup",
        never: "never",
        overdue: "Overdue",
        paused: "Backups are paused",
        stored: "Storage used",
        grown: "in 7 days",
        checked: "Last check of the store",
        copied: "Second copy complete",
        off: "not set up",
        comma: false,
    },
};

const DE: Texts = Texts {
    device: "Computer",
    job: "Backup-Auftrag",
    member: "Benutzer",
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
    warned: Words {
        wrong: "Ein Backup endete mit einer Warnung",
        over: "Das Backup endet wieder ohne Warnung",
        hint: "Alle Dateien sind im Backup. Aber das Programm danach ist gescheitert, oder eine Datei hat sich beim Lesen geändert. Was es war, siehst du in der Weboberfläche, wenn du den Lauf öffnest.",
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
    tried: Words {
        wrong: "Eine Probe zum Zurückholen ist fehlgeschlagen",
        over: "Die Probe zum Zurückholen klappt wieder",
        hint: "Einige Dateien aus dem neuesten Backup kamen nicht so zurück, wie sie gesichert wurden. Den Grund zeigt der Auftrag in der Weboberfläche. Mach ein neues Backup und starte die Probe noch einmal.",
    },
    untried: Words {
        wrong: "Das Backup konnte dreimal in Folge nicht geprüft werden",
        over: "Das Backup kann wieder geprüft werden",
        hint: "Die Probe zum Zurückholen war nicht möglich. Das heißt nicht, dass das Backup beschädigt ist. Den Grund zeigt der Auftrag in der Weboberfläche, zum Beispiel zu wenig freier Platz auf dem Computer.",
    },
    quota: Words {
        wrong: "Die Backups eines Computers brauchen mindestens 80 % seiner Speichergrenze",
        over: "Die Backups des Computers liegen wieder deutlich unter seiner Speichergrenze",
        hint: "Ist die Grenze erreicht, beginnt kein neues Backup dieses Computers. Erhöhe sie oder lösche Backups, die du nicht brauchst.",
    },
    emptied: Words {
        wrong: "Ein Ordner eines Auftrags ist leer: Im Backup davor hatte er Dateien, jetzt keine mehr",
        over: "Der Ordner hat wieder Dateien, oder die Warnung wurde abgehakt",
        hint: "Sieh nach, ob seine Dateien verschoben wurden oder ein Laufwerk fehlt. Ältere Backups haben sie noch, bis die Aufbewahrung sie löscht.",
    },
    still: Words {
        wrong: "Ein Auftrag hat seit Wochen nichts Neues gefunden, obwohl es früher fast jedes Mal etwas gab",
        over: "Der Auftrag hat wieder etwas Neues gefunden, oder die Warnung wurde abgehakt",
        hint: "Prüfe, ob du deine Dateien inzwischen in einem anderen Ordner speicherst, und nimm ihn in den Auftrag auf.",
    },
    newer: Words {
        wrong: "Es gibt eine neuere Version des Servers",
        over: "Der Server ist auf dem neuesten Stand",
        hint: "Die Weboberfläche zeigt die Version und die Befehle zum Aktualisieren. Von selbst wird nichts aktualisiert.",
    },
    drill: Words {
        wrong: "Die Notfallübung ist fällig",
        over: "Die Notfallübung ist erledigt",
        hint: "Geh ihre fünf Schritte in der Weboberfläche durch. Das dauert ein paar Minuten und zeigt, ob im Ernstfall alles bereitliegt.",
    },
    lowering: Words {
        wrong: "Jemand hat eine kürzere Schutzfrist für die Backups beantragt",
        over: "Die kürzere Schutzfrist gilt jetzt oder wurde zurückgenommen",
        hint: "Warst du das nicht, nimm sie in den Einstellungen der Weboberfläche zurück und ändere dein Passwort. Bis die bisherige Frist um ist, lässt sich kein Backup früher löschen.",
    },
    jumped: Words {
        wrong: "Die Uhr des Servers ist um mehr als einen Tag gesprungen",
        over: "Die Uhr des Servers läuft wieder gleichmäßig",
        hint: "Prüfe Datum und Uhrzeit des Servers. Die Schutzfrist richtet sich nicht nach dieser Uhr, Zeitpläne und die Zeiten der Backups aber schon.",
    },
    raised: Words {
        wrong: "Jemand hat die Schutzfrist für die Backups erhöht",
        over: "Die längere Schutzfrist gilt",
        hint: "Warst du das nicht, ändere dein Passwort. Die längere Frist gilt sofort: Bis sie um ist, kann niemand ein Backup früher löschen, auch du nicht.",
    },
    code: Words {
        wrong: "Jemand hat einen Code für den Boot-Stick eines Computers erzeugt",
        over: "Der Code für den Boot-Stick des Computers gilt nicht mehr",
        hint: "Mit diesem Code kann ein Boot-Stick alle Abbilder des Computers lesen. Warst du das nicht, ändere dein Passwort: Das beendet den Zugang sofort.",
    },
    used: Words {
        wrong: "Ein Boot-Stick hat den Code benutzt",
        over: "Der Zugang des Boot-Sticks ist beendet",
        hint: "Er kann ab jetzt alle Abbilder des Computers lesen, höchstens 7 Tage lang. Liest er 24 Stunden lang nichts, endet sein Zugang. Seine Adresse steht in der Weboberfläche im Protokoll. Warst du das nicht, ändere dein Passwort: Das beendet den Zugang sofort.",
    },
    guessed: Words {
        wrong: "Jemand kennt ein Passwort und rät den Code des zweiten Schritts",
        over: "Das Passwort kennt sonst niemand mehr",
        hint: "Das Passwort war richtig, mehrere Codes danach waren falsch. Warst du das nicht, lege jetzt ein neues Passwort fest. Weitere Versuche müssen immer länger warten.",
    },
    joined: Words {
        wrong: "Ein Benutzer wurde hinzugefügt oder neu eingeladen",
        over: "Der Benutzer wurde entfernt",
        hint: "Wer den Einladungslink hat, sieht die Computer, die für diesen Benutzer freigegeben sind. Warst du das nicht, entferne ihn unter „Benutzer“ und ändere dein Passwort.",
    },
    deleted: Words {
        wrong: "In der Weboberfläche wurden Backups gelöscht",
        over: "Die Backups sind wieder da",
        hint: "Warst du das nicht, ändere dein Passwort und sieh unter „Aktivität“ nach, was noch passiert ist. Die zweite Kopie behält gelöschte Backups so viele Tage, wie dort eingestellt ist.",
    },
    weakened: Words {
        wrong: "Der Schutz durch die zweite Kopie wurde verringert",
        over: "Die zweite Kopie schützt wie zuvor",
        hint: "Sie hat ein anderes Ziel, ist abgeschaltet oder behält gelöschte Backups weniger Tage. Weniger Tage gelten erst, wenn die bisherigen vorbei sind. Warst du das nicht, stelle es in den Einstellungen der Weboberfläche zurück und ändere dein Passwort.",
    },
    less: Words {
        wrong: "Ein Computer wird schlechter gesichert als zuvor",
        over: "Der Computer wird gesichert wie zuvor",
        hint: "Ein Auftrag behält weniger Backups, sichert weniger Dateien, läuft viel seltener, hat ein Programm verloren oder ein anderes bekommen oder ist abgeschaltet, oder der Zugang eines Computers wurde beendet. Warst du das nicht, stelle es in der Weboberfläche zurück und ändere dein Passwort.",
    },
    unlocked: Words {
        wrong: "Ein Benutzer wurde entsperrt oder braucht keinen Code mehr",
        over: "Der Benutzer ist wieder gesperrt",
        hint: "Jemand mit Admin-Zugang hat den Benutzer entsperrt oder den zweiten Schritt seiner Anmeldung entfernt. Warst du das nicht, sperre ihn unter „Benutzer“ und ändere dein Passwort.",
    },
    connected: Words {
        wrong: "Ein neuer Computer wurde verbunden",
        over: "Der Computer wurde entfernt",
        hint: "Er kann auf diesem Server sichern und dessen Speicher füllen, sieht aber keine Backups anderer Computer. Warst du das nicht, lösche ihn in der Weboberfläche und ändere dein Passwort.",
    },
    trials_off: Words {
        wrong: "Die regelmäßigen Proben zum Zurückholen wurden abgeschaltet",
        over: "Die regelmäßigen Proben zum Zurückholen laufen wieder",
        hint: "Ob die Backups zurückkommen, wird nicht mehr von selbst geprüft. Warst du das nicht, schalte die Proben in den Einstellungen der Weboberfläche wieder ein und ändere dein Passwort.",
    },
    passkey_added: Words {
        wrong: "Ein Passkey wurde hinzugefügt",
        over: "Ein Passkey wurde hinzugefügt",
        hint: "Er meldet ab jetzt ohne Passwort an. Warst das weder du noch die Person, die hier steht, ändere das Passwort: Damit verschwinden alle Passkeys. Einem Benutzer schickst du dafür eine neue Einladung.",
    },
    shared: Words {
        wrong: "Ein Link zu einer Datei oder einem Ordner wurde erstellt",
        over: "Ein Link zu einer Datei oder einem Ordner wurde erstellt",
        hint: "Wer den Link hat, bekommt die Datei oder den Ordner ohne Anmeldung. Warst du das nicht, beende den Link in den Einstellungen unter „Geteilte Links“ und ändere das Passwort.",
    },
    silenced: Words {
        wrong: "Die Einstellungen der Benachrichtigungen wurden geändert",
        over: "Die Einstellungen der Benachrichtigungen bleiben, wie sie sind",
        hint: "Hier kommen vielleicht keine Benachrichtigungen mehr an, oder nur noch ein Teil davon. Warst du das nicht, prüfe Benachrichtigungen und Schutzfrist in den Einstellungen der Weboberfläche und ändere dein Passwort.",
    },
    paused: "Die Backups dieses Computers sind pausiert. Bis du sie in der Weboberfläche oder am Computer fortsetzt, kommt kein neues dazu.",
    report: ReportWords {
        title: "Wochenbericht deiner Backups",
        week: "Backups der letzten 7 Tage",
        good: "Gut",
        gaps: "Mit Lücken",
        failed: "Fehlgeschlagen",
        newest: "Neuestes Backup",
        never: "noch nie",
        overdue: "Überfällig",
        paused: "Backups sind pausiert",
        stored: "Belegter Speicher",
        grown: "in 7 Tagen",
        checked: "Letzte Prüfung des Speichers",
        copied: "Zweite Kopie vollständig",
        off: "nicht eingerichtet",
        comma: true,
    },
};

const EL: Texts = Texts {
    device: "Υπολογιστής",
    job: "Εργασία",
    member: "Χρήστης",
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
    warned: Words {
        wrong: "Ένα αντίγραφο ασφαλείας ολοκληρώθηκε με προειδοποίηση",
        over: "Το αντίγραφο ασφαλείας ολοκληρώνεται ξανά χωρίς προειδοποίηση",
        hint: "Όλα τα αρχεία βρίσκονται στο αντίγραφο. Όμως το πρόγραμμα μετά από αυτό απέτυχε ή κάποιο αρχείο άλλαξε ενώ διαβαζόταν. Άνοιξε την εκτέλεση στη διεπαφή ιστού για να δεις τι από τα δύο.",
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
    tried: Words {
        wrong: "Μια δοκιμή ανάκτησης απέτυχε",
        over: "Η δοκιμή ανάκτησης λειτουργεί ξανά",
        hint: "Μερικά αρχεία του νεότερου αντιγράφου δεν επανήλθαν όπως αποθηκεύτηκαν. Η εργασία στη διεπαφή ιστού δείχνει την αιτία. Κάνε νέο αντίγραφο και δοκίμασε ξανά.",
    },
    untried: Words {
        wrong: "Το αντίγραφο δεν μπόρεσε να ελεγχθεί τρεις φορές στη σειρά",
        over: "Το αντίγραφο μπορεί να ελεγχθεί ξανά",
        hint: "Η δοκιμή ανάκτησης δεν ήταν δυνατή. Αυτό δεν σημαίνει ότι το αντίγραφο είναι κατεστραμμένο. Η εργασία στη διεπαφή ιστού δείχνει την αιτία, για παράδειγμα λίγο ελεύθερο χώρο στον υπολογιστή.",
    },
    quota: Words {
        wrong: "Τα αντίγραφα ενός υπολογιστή χρειάζονται τουλάχιστον το 80 % του ορίου του",
        over: "Τα αντίγραφα του υπολογιστή είναι ξανά αρκετά κάτω από το όριό του",
        hint: "Όταν φτάσει το όριο, δεν ξεκινά νέο αντίγραφο αυτού του υπολογιστή. Αύξησε το όριο ή διάγραψε αντίγραφα που δεν χρειάζεσαι.",
    },
    emptied: Words {
        wrong: "Ένας φάκελος μιας εργασίας είναι άδειος: στο προηγούμενο αντίγραφο είχε αρχεία και τώρα κανένα",
        over: "Ο φάκελος έχει ξανά αρχεία ή η προειδοποίηση απορρίφθηκε",
        hint: "Δες αν τα αρχεία του μετακινήθηκαν ή αν λείπει ένας δίσκος. Τα παλαιότερα αντίγραφα τα έχουν ακόμη, μέχρι να διαγραφούν από τη διατήρηση.",
    },
    still: Words {
        wrong: "Μια εργασία δεν βρίσκει τίποτα νέο εδώ και εβδομάδες, ενώ παλιότερα υπήρχε κάτι σχεδόν κάθε φορά",
        over: "Η εργασία βρήκε ξανά κάτι νέο ή η προειδοποίηση απορρίφθηκε",
        hint: "Έλεγξε μήπως αποθηκεύεις πλέον τα αρχεία σου σε άλλον φάκελο και πρόσθεσέ τον στην εργασία.",
    },
    newer: Words {
        wrong: "Υπάρχει νεότερη έκδοση του διακομιστή",
        over: "Ο διακομιστής είναι ενημερωμένος",
        hint: "Η διεπαφή ιστού δείχνει την έκδοση και τις εντολές για την ενημέρωση. Τίποτα δεν ενημερώνεται από μόνο του.",
    },
    drill: Words {
        wrong: "Ήρθε η ώρα για την άσκηση έκτακτης ανάγκης",
        over: "Η άσκηση έκτακτης ανάγκης ολοκληρώθηκε",
        hint: "Ακολούθησε τα πέντε βήματά της στη διεπαφή ιστού. Διαρκεί λίγα λεπτά και δείχνει αν όλα είναι έτοιμα όταν τα χρειαστείς.",
    },
    lowering: Words {
        wrong: "Κάποιος ζήτησε μικρότερη περίοδο προστασίας για τα αντίγραφα",
        over: "Η μικρότερη περίοδος προστασίας ισχύει ή ανακλήθηκε",
        hint: "Αν δεν ήσουν εσύ, ανακάλεσέ τη στις ρυθμίσεις της διεπαφής ιστού και άλλαξε τον κωδικό σου. Μέχρι να λήξει η τωρινή περίοδος, κανένα αντίγραφο δεν διαγράφεται νωρίτερα.",
    },
    jumped: Words {
        wrong: "Το ρολόι του διακομιστή άλλαξε απότομα κατά περισσότερο από μία ημέρα",
        over: "Το ρολόι του διακομιστή λειτουργεί ξανά ομαλά",
        hint: "Έλεγξε την ημερομηνία και την ώρα του διακομιστή. Η περίοδος προστασίας δεν εξαρτάται από αυτό το ρολόι, τα προγράμματα και οι ώρες των αντιγράφων όμως ναι.",
    },
    raised: Words {
        wrong: "Κάποιος μεγάλωσε την περίοδο προστασίας για τα αντίγραφα",
        over: "Η μεγαλύτερη περίοδος προστασίας ισχύει",
        hint: "Αν δεν ήσουν εσύ, άλλαξε τον κωδικό σου. Η μεγαλύτερη περίοδος ισχύει αμέσως: μέχρι να λήξει, κανείς δεν μπορεί να διαγράψει αντίγραφο νωρίτερα, ούτε εσύ.",
    },
    code: Words {
        wrong: "Κάποιος δημιούργησε κωδικό για το USB διάσωσης ενός υπολογιστή",
        over: "Ο κωδικός για το USB διάσωσης του υπολογιστή δεν ισχύει πια",
        hint: "Με αυτόν τον κωδικό ένα USB διάσωσης μπορεί να διαβάσει όλα τα είδωλα του υπολογιστή. Αν δεν ήσουν εσύ, άλλαξε τον κωδικό πρόσβασής σου: αυτό τερματίζει την πρόσβαση αμέσως.",
    },
    used: Words {
        wrong: "Ένα USB διάσωσης χρησιμοποίησε τον κωδικό",
        over: "Η πρόσβαση του USB διάσωσης τελείωσε",
        hint: "Από τώρα μπορεί να διαβάζει όλα τα είδωλα του υπολογιστή, το πολύ για 7 ημέρες. Αν δεν διαβάσει τίποτα για 24 ώρες, η πρόσβασή του τελειώνει. Η διεύθυνσή του φαίνεται στο Ημερολόγιο της διεπαφής ιστού. Αν δεν ήσουν εσύ, άλλαξε τον κωδικό πρόσβασής σου: αυτό τερματίζει την πρόσβαση αμέσως.",
    },
    guessed: Words {
        wrong: "Κάποιος ξέρει έναν κωδικό πρόσβασης και μαντεύει τον κωδικό του δεύτερου βήματος",
        over: "Κανείς άλλος δεν ξέρει πια τον κωδικό πρόσβασης",
        hint: "Ο κωδικός πρόσβασης ήταν σωστός, αρκετοί κωδικοί μετά ήταν λάθος. Αν δεν ήσουν εσύ, όρισε τώρα νέο κωδικό πρόσβασης. Οι επόμενες προσπάθειες πρέπει να περιμένουν όλο και περισσότερο.",
    },
    joined: Words {
        wrong: "Προστέθηκε ή προσκλήθηκε ξανά ένας χρήστης",
        over: "Ο χρήστης αφαιρέθηκε",
        hint: "Όποιος έχει τον σύνδεσμο της πρόσκλησης βλέπει τους υπολογιστές που είναι κοινόχρηστοι με αυτόν τον χρήστη. Αν δεν ήσουν εσύ, αφαίρεσε τον χρήστη και άλλαξε τον κωδικό πρόσβασής σου.",
    },
    deleted: Words {
        wrong: "Διαγράφηκαν αντίγραφα στη διεπαφή ιστού",
        over: "Τα αντίγραφα υπάρχουν ξανά",
        hint: "Αν δεν ήσουν εσύ, άλλαξε τον κωδικό πρόσβασής σου και δες στη διεπαφή ιστού τι άλλο έγινε. Το δεύτερο αντίγραφο κρατά τα διαγραμμένα για όσες ημέρες έχουν οριστεί εκεί.",
    },
    weakened: Words {
        wrong: "Η προστασία από το δεύτερο αντίγραφο μειώθηκε",
        over: "Το δεύτερο αντίγραφο προστατεύει όπως πριν",
        hint: "Έχει άλλη θέση, απενεργοποιήθηκε ή κρατά τα διαγραμμένα αντίγραφα για λιγότερες ημέρες. Οι λιγότερες ημέρες ισχύουν μόνο αφού περάσουν οι προηγούμενες. Αν δεν ήσουν εσύ, επανάφερέ το στις ρυθμίσεις της διεπαφής ιστού και άλλαξε τον κωδικό πρόσβασής σου.",
    },
    less: Words {
        wrong: "Ένας υπολογιστής προστατεύεται λιγότερο από πριν",
        over: "Ο υπολογιστής προστατεύεται όπως πριν",
        hint: "Μια εργασία κρατά λιγότερα αντίγραφα, περιέχει λιγότερα αρχεία, εκτελείται πολύ πιο σπάνια, έχασε ή άλλαξε ένα πρόγραμμά της ή απενεργοποιήθηκε, ή τερματίστηκε η πρόσβαση ενός υπολογιστή. Αν δεν ήσουν εσύ, επανάφερέ το στη διεπαφή ιστού και άλλαξε τον κωδικό πρόσβασής σου.",
    },
    unlocked: Words {
        wrong: "Ένας χρήστης ξεκλειδώθηκε ή δεν χρειάζεται πια κωδικό δεύτερου βήματος",
        over: "Ο χρήστης είναι ξανά κλειδωμένος",
        hint: "Κάποιος με πρόσβαση διαχειριστή ξεκλείδωσε τον χρήστη ή αφαίρεσε το δεύτερο βήμα της σύνδεσής του. Αν δεν ήσουν εσύ, κλείδωσε τον χρήστη και άλλαξε τον κωδικό πρόσβασής σου.",
    },
    connected: Words {
        wrong: "Συνδέθηκε ένας νέος υπολογιστής",
        over: "Ο υπολογιστής αφαιρέθηκε",
        hint: "Μπορεί να αποθηκεύει αντίγραφα σε αυτόν τον διακομιστή και να γεμίσει τον χώρο του, αλλά δεν βλέπει τα αντίγραφα άλλων υπολογιστών. Αν δεν ήσουν εσύ, διάγραψέ τον στη διεπαφή ιστού και άλλαξε τον κωδικό πρόσβασής σου.",
    },
    trials_off: Words {
        wrong: "Οι τακτικές δοκιμές ανάκτησης απενεργοποιήθηκαν",
        over: "Οι τακτικές δοκιμές ανάκτησης είναι ξανά ενεργές",
        hint: "Δεν ελέγχεται πια αυτόματα αν τα αντίγραφα μπορούν να ανακτηθούν. Αν δεν ήσουν εσύ, ενεργοποίησέ τες ξανά στις ρυθμίσεις της διεπαφής ιστού και άλλαξε τον κωδικό πρόσβασής σου.",
    },
    passkey_added: Words {
        wrong: "Προστέθηκε ένα κλειδί πρόσβασης",
        over: "Προστέθηκε ένα κλειδί πρόσβασης",
        hint: "Από εδώ και πέρα συνδέει χωρίς κωδικό πρόσβασης. Αν δεν ήσουν εσύ ούτε το άτομο που αναφέρεται εδώ, άλλαξε τον κωδικό πρόσβασης: έτσι αφαιρούνται όλα τα κλειδιά πρόσβασης. Σε έναν χρήστη στείλε νέα πρόσκληση.",
    },
    shared: Words {
        wrong: "Δημιουργήθηκε σύνδεσμος για αρχείο ή φάκελο",
        over: "Δημιουργήθηκε σύνδεσμος για αρχείο ή φάκελο",
        hint: "Όποιος έχει τον σύνδεσμο παίρνει το αρχείο ή τον φάκελο χωρίς λογαριασμό. Αν δεν ήσουν εσύ, τερμάτισε τον σύνδεσμο στις ρυθμίσεις, στο «Κοινόχρηστοι σύνδεσμοι», και άλλαξε τον κωδικό πρόσβασης.",
    },
    silenced: Words {
        wrong: "Οι ρυθμίσεις των ειδοποιήσεων άλλαξαν",
        over: "Οι ρυθμίσεις των ειδοποιήσεων μένουν όπως είναι",
        hint: "Ίσως εδώ δεν φτάνουν πια ειδοποιήσεις, ή φτάνουν μόνο μερικές. Αν δεν ήσουν εσύ, έλεγξε τις ειδοποιήσεις και την περίοδο προστασίας στις ρυθμίσεις της διεπαφής ιστού και άλλαξε τον κωδικό σου.",
    },
    paused: "Τα αντίγραφα αυτού του υπολογιστή είναι σε παύση. Μέχρι να τα συνεχίσεις στο περιβάλλον ιστού ή στον υπολογιστή, δεν θα υπάρξει νέο.",
    report: ReportWords {
        title: "Εβδομαδιαία αναφορά αντιγράφων",
        week: "Αντίγραφα των τελευταίων 7 ημερών",
        good: "Καλά",
        gaps: "Με κενά",
        failed: "Απέτυχαν",
        newest: "Νεότερο αντίγραφο",
        never: "ποτέ",
        overdue: "Εκπρόθεσμα",
        paused: "Τα αντίγραφα είναι σε παύση",
        stored: "Χώρος σε χρήση",
        grown: "σε 7 ημέρες",
        checked: "Τελευταίος έλεγχος του χώρου",
        copied: "Πλήρες δεύτερο αντίγραφο",
        off: "δεν έχει ρυθμιστεί",
        comma: true,
    },
};

const ES: Texts = Texts {
    device: "Equipo",
    job: "Tarea",
    member: "Usuario",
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
    warned: Words {
        wrong: "Una copia de seguridad terminó con una advertencia",
        over: "La copia de seguridad vuelve a terminar sin advertencias",
        hint: "Todos los archivos están en la copia. Pero el programa posterior falló o un archivo cambió mientras se leía. Abre la ejecución en la interfaz web para ver qué fue.",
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
    tried: Words {
        wrong: "Una prueba de recuperación ha fallado",
        over: "La prueba de recuperación vuelve a funcionar",
        hint: "Algunos archivos de la copia más reciente no volvieron tal como se guardaron. La tarea en la interfaz web muestra el motivo. Haz una copia nueva y repite la prueba.",
    },
    untried: Words {
        wrong: "No se pudo comprobar la copia tres veces seguidas",
        over: "La copia se puede comprobar de nuevo",
        hint: "La prueba de recuperación no fue posible. Eso no significa que la copia esté dañada. La tarea en la interfaz web muestra el motivo, por ejemplo, poco espacio libre en el equipo.",
    },
    quota: Words {
        wrong: "Las copias de un equipo ocupan al menos el 80 % de su límite",
        over: "Las copias del equipo vuelven a estar claramente por debajo de su límite",
        hint: "Al llegar al límite no empieza ninguna copia nueva de este equipo. Aumenta el límite o elimina copias que no necesites.",
    },
    emptied: Words {
        wrong: "Una carpeta de una tarea está vacía: en la copia anterior tenía archivos y ahora ninguno",
        over: "La carpeta vuelve a tener archivos o se ha descartado el aviso",
        hint: "Mira si sus archivos se han movido o si falta una unidad. Las copias anteriores aún los tienen hasta que la retención las elimine.",
    },
    still: Words {
        wrong: "Una tarea no encuentra nada nuevo desde hace semanas, aunque antes había algo casi siempre",
        over: "La tarea ha vuelto a encontrar algo nuevo o se ha descartado el aviso",
        hint: "Comprueba si ahora guardas tus archivos en otra carpeta y añádela a la tarea.",
    },
    newer: Words {
        wrong: "Hay una versión más reciente del servidor",
        over: "El servidor está actualizado",
        hint: "La interfaz web muestra la versión y los comandos para actualizar. Nada se actualiza por sí solo.",
    },
    drill: Words {
        wrong: "Toca hacer el simulacro de emergencia",
        over: "El simulacro de emergencia está hecho",
        hint: "Sigue sus cinco pasos en la interfaz web. Lleva unos minutos y muestra si todo está a mano cuando lo necesites.",
    },
    lowering: Words {
        wrong: "Alguien ha pedido un periodo de bloqueo más corto para las copias",
        over: "El periodo de bloqueo más corto ya se aplica o se ha retirado",
        hint: "Si no has sido tú, retíralo en los ajustes de la interfaz web y cambia tu contraseña. Hasta que termine el periodo actual, ninguna copia se puede eliminar antes.",
    },
    jumped: Words {
        wrong: "El reloj del servidor ha saltado más de un día",
        over: "El reloj del servidor vuelve a funcionar con regularidad",
        hint: "Comprueba la fecha y la hora del servidor. El periodo de bloqueo no depende de ese reloj, pero las programaciones y las horas de las copias sí.",
    },
    raised: Words {
        wrong: "Alguien ha alargado el periodo de bloqueo de las copias",
        over: "El periodo de bloqueo más largo ya se aplica",
        hint: "Si no has sido tú, cambia tu contraseña. El periodo más largo se aplica de inmediato: hasta que termine, nadie puede eliminar una copia antes, tampoco tú.",
    },
    code: Words {
        wrong: "Alguien ha creado un código para el USB de arranque de un equipo",
        over: "El código para el USB de arranque del equipo ya no es válido",
        hint: "Con este código, un USB de arranque puede leer todas las imágenes del equipo. Si no has sido tú, cambia tu contraseña: eso termina el acceso de inmediato.",
    },
    used: Words {
        wrong: "Un USB de arranque ha usado el código",
        over: "El acceso del USB de arranque ha terminado",
        hint: "Desde ahora puede leer todas las imágenes del equipo, durante 7 días como máximo. Si no lee nada en 24 horas, su acceso termina. Su dirección aparece en el Registro de actividad de la interfaz web. Si no has sido tú, cambia tu contraseña: eso termina el acceso de inmediato.",
    },
    guessed: Words {
        wrong: "Alguien conoce una contraseña y prueba códigos del segundo paso",
        over: "Nadie más conoce ya la contraseña",
        hint: "La contraseña era correcta y varios códigos después eran erróneos. Si no has sido tú, pon ahora una contraseña nueva. Los siguientes intentos tienen que esperar cada vez más.",
    },
    joined: Words {
        wrong: "Se ha añadido o invitado de nuevo a un usuario",
        over: "Se ha eliminado el usuario",
        hint: "Quien tenga el enlace de invitación ve los equipos compartidos con este usuario. Si no has sido tú, elimina el usuario y cambia tu contraseña.",
    },
    deleted: Words {
        wrong: "Se han eliminado copias en la interfaz web",
        over: "Las copias vuelven a estar ahí",
        hint: "Si no has sido tú, cambia tu contraseña y mira en la interfaz web qué más ha pasado. La segunda copia conserva lo eliminado los días indicados allí.",
    },
    weakened: Words {
        wrong: "Se ha reducido la protección de la segunda copia",
        over: "La segunda copia protege como antes",
        hint: "Tiene otro destino, está desactivada o conserva lo eliminado menos días. Los días más cortos solo valen cuando hayan pasado los anteriores. Si no has sido tú, restáuralo en los ajustes de la interfaz web y cambia tu contraseña.",
    },
    less: Words {
        wrong: "Un equipo está peor protegido que antes",
        over: "El equipo está protegido como antes",
        hint: "Una tarea conserva menos copias, incluye menos archivos, se ejecuta con mucha menos frecuencia, ha perdido o cambiado un programa o está desactivada, o se ha retirado el acceso de un equipo. Si no has sido tú, restáuralo en la interfaz web y cambia tu contraseña.",
    },
    unlocked: Words {
        wrong: "Se ha desbloqueado a un usuario o ya no necesita código",
        over: "El usuario vuelve a estar bloqueado",
        hint: "Alguien con acceso de administrador ha desbloqueado al usuario o ha quitado el segundo paso de su inicio de sesión. Si no has sido tú, bloquea al usuario y cambia tu contraseña.",
    },
    connected: Words {
        wrong: "Se ha conectado un equipo nuevo",
        over: "El equipo se ha eliminado",
        hint: "Puede guardar copias en este servidor y llenar su almacenamiento, pero no ve las copias de otros equipos. Si no has sido tú, elimínalo en la interfaz web y cambia tu contraseña.",
    },
    trials_off: Words {
        wrong: "Se han desactivado las pruebas de recuperación periódicas",
        over: "Las pruebas de recuperación periódicas vuelven a estar activas",
        hint: "Ya no se comprueba automáticamente si las copias se pueden recuperar. Si no has sido tú, vuelve a activarlas en los ajustes de la interfaz web y cambia tu contraseña.",
    },
    passkey_added: Words {
        wrong: "Se ha añadido una llave de acceso",
        over: "Se ha añadido una llave de acceso",
        hint: "A partir de ahora inicia sesión sin contraseña. Si no has sido tú ni la persona que aparece aquí, cambia la contraseña: así se eliminan todas las llaves de acceso. A un usuario envíale una nueva invitación.",
    },
    shared: Words {
        wrong: "Se ha creado un enlace a un archivo o una carpeta",
        over: "Se ha creado un enlace a un archivo o una carpeta",
        hint: "Quien tenga el enlace recibe ese archivo o esa carpeta sin cuenta. Si no has sido tú, termina el enlace en los ajustes, en «Enlaces compartidos», y cambia la contraseña.",
    },
    silenced: Words {
        wrong: "Se han cambiado los ajustes de los avisos",
        over: "Los ajustes de los avisos siguen igual",
        hint: "Puede que aquí ya no lleguen avisos, o solo algunos. Si no has sido tú, comprueba los avisos y el periodo de bloqueo en los ajustes de la interfaz web y cambia tu contraseña.",
    },
    paused: "Las copias de este equipo están en pausa. Hasta que las reanudes en la interfaz web o en el equipo, no habrá ninguna nueva.",
    report: ReportWords {
        title: "Informe semanal de copias",
        week: "Copias de los últimos 7 días",
        good: "Buenas",
        gaps: "Con huecos",
        failed: "Fallidas",
        newest: "Copia más reciente",
        never: "nunca",
        overdue: "Atrasadas",
        paused: "Las copias están en pausa",
        stored: "Espacio usado",
        grown: "en 7 días",
        checked: "Última comprobación del almacenamiento",
        copied: "Segunda copia completa",
        off: "sin configurar",
        comma: true,
    },
};

const FR: Texts = Texts {
    device: "Ordinateur",
    job: "Tâche",
    member: "Utilisateur",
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
    warned: Words {
        wrong: "Une sauvegarde s'est terminée avec un avertissement",
        over: "La sauvegarde se termine de nouveau sans avertissement",
        hint: "Tous les fichiers sont dans la sauvegarde. Mais le programme lancé après a échoué, ou un fichier a changé pendant sa lecture. Ouvre l'exécution dans l'interface web pour voir ce que c'était.",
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
    tried: Words {
        wrong: "Un essai de récupération a échoué",
        over: "L'essai de récupération fonctionne de nouveau",
        hint: "Quelques fichiers de la sauvegarde la plus récente ne sont pas revenus tels qu'ils avaient été sauvegardés. La tâche dans l'interface web indique la raison. Fais une nouvelle sauvegarde et recommence l'essai.",
    },
    untried: Words {
        wrong: "La sauvegarde n'a pas pu être vérifiée trois fois de suite",
        over: "La sauvegarde peut de nouveau être vérifiée",
        hint: "L'essai de récupération n'a pas été possible. Cela ne veut pas dire que la sauvegarde est endommagée. La tâche dans l'interface web indique la raison, par exemple trop peu d'espace libre sur l'ordinateur.",
    },
    quota: Words {
        wrong: "Les sauvegardes d'un ordinateur occupent au moins 80 % de sa limite",
        over: "Les sauvegardes de l'ordinateur sont de nouveau nettement sous sa limite",
        hint: "Une fois la limite atteinte, aucune nouvelle sauvegarde de cet ordinateur ne commence. Augmente la limite ou supprime les sauvegardes inutiles.",
    },
    emptied: Words {
        wrong: "Un dossier d'une tâche est vide : il contenait des fichiers dans la sauvegarde précédente et n'en a plus aucun",
        over: "Le dossier contient de nouveau des fichiers, ou l'avertissement a été écarté",
        hint: "Regarde si ses fichiers ont été déplacés ou si un lecteur manque. Les sauvegardes plus anciennes les ont encore, jusqu'à ce que la conservation les supprime.",
    },
    still: Words {
        wrong: "Une tâche ne trouve rien de nouveau depuis des semaines, alors qu'il y avait presque toujours quelque chose avant",
        over: "La tâche a de nouveau trouvé quelque chose, ou l'avertissement a été écarté",
        hint: "Vérifie si tu enregistres désormais tes fichiers dans un autre dossier et ajoute-le à la tâche.",
    },
    newer: Words {
        wrong: "Une version plus récente du serveur est disponible",
        over: "Le serveur est à jour",
        hint: "L'interface web affiche la version et les commandes de mise à jour. Rien ne se met à jour tout seul.",
    },
    drill: Words {
        wrong: "L'exercice d'urgence est à faire",
        over: "L'exercice d'urgence est terminé",
        hint: "Suis ses cinq étapes dans l'interface web. Cela prend quelques minutes et montre si tout est prêt le jour où tu en as besoin.",
    },
    lowering: Words {
        wrong: "Quelqu'un a demandé un délai de protection plus court pour les sauvegardes",
        over: "Le délai de protection plus court est en vigueur ou a été retiré",
        hint: "Si ce n'était pas toi, retire-le dans les paramètres de l'interface web et change ton mot de passe. Tant que le délai actuel n'est pas écoulé, aucune sauvegarde ne peut être supprimée plus tôt.",
    },
    jumped: Words {
        wrong: "L'horloge du serveur a sauté de plus d'un jour",
        over: "L'horloge du serveur avance de nouveau régulièrement",
        hint: "Vérifie la date et l'heure du serveur. Le délai de protection ne dépend pas de cette horloge, mais les planifications et les heures des sauvegardes, si.",
    },
    raised: Words {
        wrong: "Quelqu'un a allongé le délai de protection des sauvegardes",
        over: "Le délai de protection plus long est en vigueur",
        hint: "Si ce n'était pas toi, change ton mot de passe. Le délai plus long s'applique tout de suite : tant qu'il n'est pas écoulé, personne ne peut supprimer une sauvegarde plus tôt, pas même toi.",
    },
    code: Words {
        wrong: "Quelqu'un a créé un code pour la clé de secours d'un ordinateur",
        over: "Le code pour la clé de secours de l'ordinateur n'est plus valable",
        hint: "Avec ce code, une clé de secours peut lire toutes les images de l'ordinateur. Si ce n'était pas toi, change ton mot de passe : cela met fin à l'accès tout de suite.",
    },
    used: Words {
        wrong: "Une clé de secours a utilisé le code",
        over: "L'accès de la clé de secours est terminé",
        hint: "Elle peut désormais lire toutes les images de l'ordinateur, pendant 7 jours au plus. Si elle ne lit rien pendant 24 heures, son accès prend fin. Son adresse figure dans le Journal de l'interface web. Si ce n'était pas toi, change ton mot de passe : cela met fin à l'accès tout de suite.",
    },
    guessed: Words {
        wrong: "Quelqu'un connaît un mot de passe et devine le code de la deuxième étape",
        over: "Plus personne d'autre ne connaît le mot de passe",
        hint: "Le mot de passe était bon, plusieurs codes ensuite étaient faux. Si ce n'était pas toi, choisis tout de suite un nouveau mot de passe. Les essais suivants doivent attendre de plus en plus longtemps.",
    },
    joined: Words {
        wrong: "Un utilisateur a été ajouté ou invité à nouveau",
        over: "L'utilisateur a été supprimé",
        hint: "Toute personne qui a le lien d'invitation voit les ordinateurs partagés avec cet utilisateur. Si ce n'était pas toi, supprime l'utilisateur et change ton mot de passe.",
    },
    deleted: Words {
        wrong: "Des sauvegardes ont été supprimées dans l'interface web",
        over: "Les sauvegardes sont de retour",
        hint: "Si ce n'était pas toi, change ton mot de passe et regarde dans l'interface web ce qui s'est passé d'autre. La deuxième copie garde ce qui a été supprimé pendant le nombre de jours réglé.",
    },
    weakened: Words {
        wrong: "La protection par la deuxième copie a été réduite",
        over: "La deuxième copie protège comme avant",
        hint: "Elle a une autre destination, est désactivée ou garde ce qui a été supprimé moins de jours. La durée plus courte ne vaut qu'une fois la précédente écoulée. Si ce n'était pas toi, rétablis-la dans les paramètres de l'interface web et change ton mot de passe.",
    },
    less: Words {
        wrong: "Un ordinateur est moins bien sauvegardé qu'avant",
        over: "L'ordinateur est sauvegardé comme avant",
        hint: "Une tâche garde moins de sauvegardes, contient moins de fichiers, s'exécute beaucoup moins souvent, a perdu ou changé un programme ou est désactivée, ou l'accès d'un ordinateur a été retiré. Si ce n'était pas toi, rétablis-la dans l'interface web et change ton mot de passe.",
    },
    unlocked: Words {
        wrong: "Un utilisateur a été débloqué ou n'a plus besoin de code",
        over: "L'utilisateur est de nouveau bloqué",
        hint: "Une personne avec l'accès administrateur a débloqué l'utilisateur ou retiré la deuxième étape de sa connexion. Si ce n'était pas toi, bloque l'utilisateur et change ton mot de passe.",
    },
    connected: Words {
        wrong: "Un nouvel ordinateur a été connecté",
        over: "L'ordinateur a été supprimé",
        hint: "Il peut sauvegarder sur ce serveur et remplir son stockage, mais ne voit pas les sauvegardes des autres ordinateurs. Si ce n'était pas toi, supprime-le dans l'interface web et change ton mot de passe.",
    },
    trials_off: Words {
        wrong: "Les essais de récupération réguliers ont été désactivés",
        over: "Les essais de récupération réguliers sont de nouveau actifs",
        hint: "Plus rien ne vérifie automatiquement si les sauvegardes peuvent être récupérées. Si ce n'était pas toi, réactive-les dans les paramètres de l'interface web et change ton mot de passe.",
    },
    passkey_added: Words {
        wrong: "Une clé d'accès a été ajoutée",
        over: "Une clé d'accès a été ajoutée",
        hint: "Elle permet désormais de se connecter sans mot de passe. Si ce n'était ni toi ni la personne nommée ici, change le mot de passe : cela retire toutes les clés d'accès. Pour un utilisateur, envoie une nouvelle invitation.",
    },
    shared: Words {
        wrong: "Un lien vers un fichier ou un dossier a été créé",
        over: "Un lien vers un fichier ou un dossier a été créé",
        hint: "Toute personne qui a le lien obtient ce fichier ou ce dossier sans compte. Si ce n'était pas toi, mets fin au lien dans les paramètres, sous « Liens partagés », et change le mot de passe.",
    },
    silenced: Words {
        wrong: "Les réglages des notifications ont été modifiés",
        over: "Les réglages des notifications restent tels quels",
        hint: "Il se peut qu'aucune notification n'arrive plus ici, ou seulement une partie. Si ce n'était pas toi, vérifie les notifications et le délai de protection dans les paramètres de l'interface web et change ton mot de passe.",
    },
    paused: "Les sauvegardes de cet ordinateur sont en pause. Tant que tu ne les reprends pas dans l'interface web ou sur l'ordinateur, il n'y en aura pas de nouvelle.",
    report: ReportWords {
        title: "Rapport hebdomadaire des sauvegardes",
        week: "Sauvegardes des 7 derniers jours",
        good: "Bonnes",
        gaps: "Avec des lacunes",
        failed: "Échouées",
        newest: "Sauvegarde la plus récente",
        never: "jamais",
        overdue: "En retard",
        paused: "Les sauvegardes sont en pause",
        stored: "Espace utilisé",
        grown: "en 7 jours",
        checked: "Dernière vérification du stockage",
        copied: "Deuxième copie complète",
        off: "non configurée",
        comma: true,
    },
};

const IT: Texts = Texts {
    device: "Computer",
    job: "Attività",
    member: "Utente",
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
    warned: Words {
        wrong: "Un backup è terminato con un avviso",
        over: "Il backup termina di nuovo senza avvisi",
        hint: "Tutti i file sono nel backup. Ma il programma successivo non è riuscito, oppure un file è cambiato durante la lettura. Apri l'esecuzione nell'interfaccia web per vedere quale dei due.",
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
    tried: Words {
        wrong: "Una prova di recupero non è riuscita",
        over: "La prova di recupero funziona di nuovo",
        hint: "Alcuni file del backup più recente non sono tornati come erano stati salvati. L'attività nell'interfaccia web mostra il motivo. Fai un nuovo backup e ripeti la prova.",
    },
    untried: Words {
        wrong: "Non è stato possibile controllare il backup per tre volte di seguito",
        over: "Il backup può di nuovo essere controllato",
        hint: "La prova di recupero non è stata possibile. Questo non significa che il backup sia danneggiato. L'attività nell'interfaccia web mostra il motivo, per esempio poco spazio libero sul computer.",
    },
    quota: Words {
        wrong: "I backup di un computer occupano almeno l'80 % del suo limite",
        over: "I backup del computer sono di nuovo ben sotto il suo limite",
        hint: "Raggiunto il limite, non inizia nessun nuovo backup di questo computer. Aumenta il limite o elimina i backup che non ti servono.",
    },
    emptied: Words {
        wrong: "Una cartella di un'attività è vuota: nel backup precedente aveva dei file e ora nessuno",
        over: "La cartella ha di nuovo dei file, oppure l'avviso è stato ignorato",
        hint: "Controlla se i suoi file sono stati spostati o se manca un'unità. I backup più vecchi li hanno ancora, finché la conservazione non li elimina.",
    },
    still: Words {
        wrong: "Un'attività non trova nulla di nuovo da settimane, anche se prima c'era qualcosa quasi ogni volta",
        over: "L'attività ha trovato di nuovo qualcosa, oppure l'avviso è stato ignorato",
        hint: "Controlla se ormai salvi i tuoi file in un'altra cartella e aggiungila all'attività.",
    },
    newer: Words {
        wrong: "C'è una versione più recente del server",
        over: "Il server è aggiornato",
        hint: "L'interfaccia web mostra la versione e i comandi per aggiornare. Nulla si aggiorna da solo.",
    },
    drill: Words {
        wrong: "È ora dell'esercitazione di emergenza",
        over: "L'esercitazione di emergenza è completata",
        hint: "Segui i suoi cinque passi nell'interfaccia web. Bastano pochi minuti e mostra se tutto è a portata di mano quando serve.",
    },
    lowering: Words {
        wrong: "Qualcuno ha chiesto un periodo di protezione più breve per i backup",
        over: "Il periodo di protezione più breve è in vigore o è stato ritirato",
        hint: "Se non sei stato tu, ritiralo nelle impostazioni dell'interfaccia web e cambia la password. Finché il periodo attuale non è trascorso, nessun backup può essere eliminato prima.",
    },
    jumped: Words {
        wrong: "L'orologio del server è saltato di più di un giorno",
        over: "L'orologio del server procede di nuovo regolarmente",
        hint: "Controlla data e ora del server. Il periodo di protezione non dipende da questo orologio, le pianificazioni e gli orari dei backup invece sì.",
    },
    raised: Words {
        wrong: "Qualcuno ha allungato il periodo di protezione dei backup",
        over: "Il periodo di protezione più lungo è in vigore",
        hint: "Se non sei stato tu, cambia la password. Il periodo più lungo vale subito: finché non è trascorso, nessuno può eliminare un backup prima, nemmeno tu.",
    },
    code: Words {
        wrong: "Qualcuno ha creato un codice per la chiavetta di avvio di un computer",
        over: "Il codice per la chiavetta di avvio del computer non è più valido",
        hint: "Con questo codice una chiavetta di avvio può leggere tutte le immagini del computer. Se non sei stato tu, cambia la password: l'accesso termina subito.",
    },
    used: Words {
        wrong: "Una chiavetta di avvio ha usato il codice",
        over: "L'accesso della chiavetta di avvio è terminato",
        hint: "Da ora può leggere tutte le immagini del computer, per 7 giorni al massimo. Se non legge nulla per 24 ore, il suo accesso termina. Il suo indirizzo è nel Registro attività dell'interfaccia web. Se non sei stato tu, cambia la password: l'accesso termina subito.",
    },
    guessed: Words {
        wrong: "Qualcuno conosce una password e prova a indovinare il codice del secondo passaggio",
        over: "Nessun altro conosce più la password",
        hint: "La password era giusta, diversi codici dopo erano sbagliati. Se non sei stato tu, imposta subito una nuova password. I tentativi successivi devono aspettare sempre di più.",
    },
    joined: Words {
        wrong: "Un utente è stato aggiunto o invitato di nuovo",
        over: "L'utente è stato rimosso",
        hint: "Chi ha il link di invito vede i computer condivisi con questo utente. Se non sei stato tu, rimuovi l'utente e cambia la password.",
    },
    deleted: Words {
        wrong: "Sono stati eliminati dei backup nell'interfaccia web",
        over: "I backup ci sono di nuovo",
        hint: "Se non sei stato tu, cambia la password e guarda nell'interfaccia web che cos'altro è successo. La seconda copia conserva ciò che è stato eliminato per i giorni impostati.",
    },
    weakened: Words {
        wrong: "La protezione della seconda copia è stata ridotta",
        over: "La seconda copia protegge come prima",
        hint: "Ha un'altra destinazione, è disattivata o conserva ciò che è stato eliminato per meno giorni. I giorni ridotti valgono solo quando sono passati quelli di prima. Se non sei stato tu, ripristinala nelle impostazioni dell'interfaccia web e cambia la password.",
    },
    less: Words {
        wrong: "Un computer è protetto meno di prima",
        over: "Il computer è protetto come prima",
        hint: "Un'attività conserva meno backup, contiene meno file, viene eseguita molto più di rado, ha perso o cambiato un programma o è disattivata, oppure l'accesso di un computer è stato revocato. Se non sei stato tu, ripristina tutto nell'interfaccia web e cambia la password.",
    },
    unlocked: Words {
        wrong: "Un utente è stato sbloccato o non ha più bisogno del codice",
        over: "L'utente è di nuovo bloccato",
        hint: "Qualcuno con accesso di amministratore ha sbloccato l'utente o rimosso il secondo passaggio del suo accesso. Se non sei stato tu, blocca l'utente e cambia la password.",
    },
    connected: Words {
        wrong: "Un nuovo computer è stato collegato",
        over: "Il computer è stato rimosso",
        hint: "Può salvare backup su questo server e riempirne lo spazio, ma non vede i backup di altri computer. Se non sei stato tu, eliminalo nell'interfaccia web e cambia la password.",
    },
    trials_off: Words {
        wrong: "Le prove di recupero periodiche sono state disattivate",
        over: "Le prove di recupero periodiche sono di nuovo attive",
        hint: "Non si controlla più automaticamente se i backup si possono recuperare. Se non sei stato tu, riattivale nelle impostazioni dell'interfaccia web e cambia la password.",
    },
    passkey_added: Words {
        wrong: "È stata aggiunta una passkey",
        over: "È stata aggiunta una passkey",
        hint: "D'ora in poi permette di accedere senza password. Se non sei stato tu né la persona indicata qui, cambia la password: così vengono rimosse tutte le passkey. A un utente invia un nuovo invito.",
    },
    shared: Words {
        wrong: "È stato creato un link a un file o a una cartella",
        over: "È stato creato un link a un file o a una cartella",
        hint: "Chi ha il link ottiene quel file o quella cartella senza account. Se non sei stato tu, termina il link nelle impostazioni, in \"Link condivisi\", e cambia la password.",
    },
    silenced: Words {
        wrong: "Le impostazioni delle notifiche sono state modificate",
        over: "Le impostazioni delle notifiche restano come sono",
        hint: "Forse qui non arriveranno più notifiche, o solo una parte. Se non sei stato tu, controlla le notifiche e il periodo di protezione nelle impostazioni dell'interfaccia web e cambia la password.",
    },
    paused: "I backup di questo computer sono in pausa. Finché non li riprendi nell'interfaccia web o sul computer, non ce ne saranno di nuovi.",
    report: ReportWords {
        title: "Rapporto settimanale dei backup",
        week: "Backup degli ultimi 7 giorni",
        good: "Riusciti",
        gaps: "Con lacune",
        failed: "Non riusciti",
        newest: "Backup più recente",
        never: "mai",
        overdue: "In ritardo",
        paused: "I backup sono in pausa",
        stored: "Spazio usato",
        grown: "in 7 giorni",
        checked: "Ultimo controllo dell'archivio",
        copied: "Seconda copia completa",
        off: "non configurata",
        comma: true,
    },
};

const JA: Texts = Texts {
    device: "コンピューター",
    job: "ジョブ",
    member: "ユーザー",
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
    warned: Words {
        wrong: "バックアップが警告付きで終了しました",
        over: "バックアップが再び警告なしで終了しています",
        hint: "すべてのファイルはバックアップに入っています。ただし、バックアップ後のプログラムが失敗したか、読み取り中にファイルが変更されました。どちらかを確認するには、ウェブ画面でその実行を開いてください。",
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
    tried: Words {
        wrong: "復元テストに失敗しました",
        over: "復元テストが再び成功しました",
        hint: "最新のバックアップの一部のファイルが、保存したときと同じ状態に戻りませんでした。理由はウェブ画面のジョブに表示されます。新しいバックアップを作成して、もう一度テストしてください。",
    },
    untried: Words {
        wrong: "バックアップを3回続けて確認できませんでした",
        over: "バックアップを再び確認できるようになりました",
        hint: "復元テストを実行できませんでした。バックアップが壊れているという意味ではありません。コンピューターの空き容量不足などの理由は、ウェブ画面のジョブに表示されます。",
    },
    quota: Words {
        wrong: "コンピューターのバックアップが上限の 80 % 以上を使っています",
        over: "コンピューターのバックアップは再び上限を十分に下回っています",
        hint: "上限に達すると、このコンピューターの新しいバックアップは始まりません。上限を上げるか、不要なバックアップを削除してください。",
    },
    emptied: Words {
        wrong: "ジョブのフォルダーが空です。前回のバックアップにはファイルがありましたが、今はありません",
        over: "フォルダーに再びファイルがあるか、警告が確認済みになりました",
        hint: "ファイルが移動されていないか、ドライブが外れていないか確認してください。古いバックアップには、保持設定で削除されるまで残っています。",
    },
    still: Words {
        wrong: "ジョブで数週間、新しいものが見つかっていません。以前はほぼ毎回ありました",
        over: "ジョブで再び新しいものが見つかったか、警告が確認済みになりました",
        hint: "ファイルを別のフォルダーに保存するようになっていないか確認し、そのフォルダーをジョブに追加してください。",
    },
    newer: Words {
        wrong: "サーバーの新しいバージョンがあります",
        over: "サーバーは最新です",
        hint: "Web 画面にバージョンと更新用のコマンドが表示されます。自動では更新されません。",
    },
    drill: Words {
        wrong: "緊急時の訓練の時期です",
        over: "緊急時の訓練が終わりました",
        hint: "Web 画面で 5 つの手順を進めてください。数分で終わり、いざというときに必要なものがそろっているか確認できます。",
    },
    lowering: Words {
        wrong: "バックアップの削除禁止期間の短縮が申請されました",
        over: "削除禁止期間の短縮が有効になったか、取り消されました",
        hint: "心当たりがない場合は、Web 画面の設定で取り消し、パスワードを変更してください。現在の期間が過ぎるまで、バックアップが早く削除されることはありません。",
    },
    jumped: Words {
        wrong: "サーバーの時計が 1 日を超えてずれました",
        over: "サーバーの時計は再び正常に進んでいます",
        hint: "サーバーの日付と時刻を確認してください。削除禁止期間はこの時計に左右されませんが、スケジュールとバックアップの時刻は左右されます。",
    },
    raised: Words {
        wrong: "バックアップの削除禁止期間が延長されました",
        over: "延長された削除禁止期間が有効です",
        hint: "心当たりがない場合は、パスワードを変更してください。延長された期間はすぐに有効になります。その期間が過ぎるまで、あなたも含めて誰もバックアップを早く削除できません。",
    },
    code: Words {
        wrong: "コンピューターの起動用 USB のコードが作成されました",
        over: "コンピューターの起動用 USB のコードは無効になりました",
        hint: "このコードがあれば、起動用 USB でそのコンピューターのすべてのイメージを読み取れます。心当たりがない場合は、パスワードを変更してください。アクセスはすぐに終了します。",
    },
    used: Words {
        wrong: "起動用 USB がコードを使用しました",
        over: "起動用 USB のアクセスは終了しました",
        hint: "これから最長 7 日間、そのコンピューターのすべてのイメージを読み取れます。24 時間何も読み取らないと、アクセスは終了します。アクセス元のアドレスは Web 画面の「操作記録」に表示されます。心当たりがない場合は、パスワードを変更してください。アクセスはすぐに終了します。",
    },
    guessed: Words {
        wrong: "誰かがパスワードを知っていて、2 段階目のコードを推測しています",
        over: "パスワードを知る人はほかにいなくなりました",
        hint: "パスワードは正しく、その後のコードが何度も間違っていました。心当たりがない場合は、すぐに新しいパスワードを設定してください。以後の試行は待ち時間がどんどん長くなります。",
    },
    joined: Words {
        wrong: "ユーザーが追加されたか、もう一度招待されました",
        over: "ユーザーが削除されました",
        hint: "招待リンクを持つ人は、このユーザーと共有しているコンピューターを見られます。心当たりがない場合は、そのユーザーを削除し、パスワードを変更してください。",
    },
    deleted: Words {
        wrong: "Web 画面でバックアップが削除されました",
        over: "バックアップが元に戻りました",
        hint: "心当たりがない場合は、パスワードを変更し、ほかに何が行われたかを Web 画面で確認してください。2 つ目のコピーは、設定した日数の間、削除されたバックアップを残します。",
    },
    weakened: Words {
        wrong: "2 つ目のコピーによる保護が弱められました",
        over: "2 つ目のコピーは以前と同じように保護しています",
        hint: "保存先が変わったか、オフになったか、削除されたバックアップを残す日数が短くなりました。短い日数は、これまでの日数が過ぎてから有効になります。心当たりがない場合は、Web 画面の設定で元に戻し、パスワードを変更してください。",
    },
    less: Words {
        wrong: "コンピューターのバックアップが以前より弱められました",
        over: "コンピューターは以前と同じようにバックアップされています",
        hint: "ジョブが残すバックアップや対象のファイルが減ったか、実行の間隔が大幅に延びたか、一緒に動くプログラムが外されたか変更されたか、ジョブがオフになったか、コンピューターのアクセスが取り消されました。心当たりがない場合は、Web 画面で元に戻し、パスワードを変更してください。",
    },
    unlocked: Words {
        wrong: "ユーザーのロックが解除されたか、コードが不要になりました",
        over: "ユーザーは再びロックされています",
        hint: "管理者の権限で、ユーザーのロックが解除されたか、サインインの 2 段階目が削除されました。心当たりがない場合は、そのユーザーをロックし、パスワードを変更してください。",
    },
    connected: Words {
        wrong: "新しいコンピューターが接続されました",
        over: "コンピューターは削除されました",
        hint: "このコンピューターはこのサーバーにバックアップでき、容量を使い切ることもできますが、ほかのコンピューターのバックアップは見られません。心当たりがない場合は、Web 画面で削除し、パスワードを変更してください。",
    },
    trials_off: Words {
        wrong: "定期的な復元テストがオフになりました",
        over: "定期的な復元テストは再びオンです",
        hint: "バックアップを取り戻せるかどうかは、自動では確かめられなくなりました。心当たりがない場合は、Web 画面の設定でもう一度オンにし、パスワードを変更してください。",
    },
    passkey_added: Words {
        wrong: "パスキーが追加されました",
        over: "パスキーが追加されました",
        hint: "今後はこのパスキーでパスワードなしにサインインできます。あなたにも、ここに名前のある人にも心当たりがない場合は、パスワードを変更してください。パスキーがすべて削除されます。ユーザーには新しい招待を送ってください。",
    },
    shared: Words {
        wrong: "ファイルまたはフォルダーへのリンクが作成されました",
        over: "ファイルまたはフォルダーへのリンクが作成されました",
        hint: "リンクを知っている人は、アカウントなしでそのファイルまたはフォルダーを入手できます。心当たりがない場合は、設定の「共有リンク」でリンクを無効にし、パスワードを変更してください。",
    },
    silenced: Words {
        wrong: "通知の設定が変更されました",
        over: "通知の設定はそのままです",
        hint: "ここには今後通知が届かないか、一部しか届かない可能性があります。心当たりがない場合は、Web 画面の設定で通知と削除禁止期間を確認し、パスワードを変更してください。",
    },
    paused: "このコンピューターのバックアップは一時停止中です。Web 画面またはコンピューターで再開するまで、新しいバックアップは作成されません。",
    report: ReportWords {
        title: "バックアップの週間レポート",
        week: "過去 7 日間のバックアップ",
        good: "正常",
        gaps: "不足あり",
        failed: "失敗",
        newest: "最新のバックアップ",
        never: "なし",
        overdue: "遅延",
        paused: "バックアップは一時停止中です",
        stored: "使用中の容量",
        grown: "7 日間",
        checked: "ストアの最終チェック",
        copied: "2 つ目のコピーの完了",
        off: "未設定",
        comma: false,
    },
};

const PL: Texts = Texts {
    device: "Komputer",
    job: "Zadanie",
    member: "Użytkownik",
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
    warned: Words {
        wrong: "Kopia zapasowa zakończyła się ostrzeżeniem",
        over: "Kopia zapasowa znów kończy się bez ostrzeżeń",
        hint: "Wszystkie pliki są w kopii. Jednak program uruchamiany po niej nie powiódł się albo jakiś plik zmienił się podczas odczytu. Otwórz przebieg w interfejsie WWW, aby zobaczyć, co się stało.",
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
    tried: Words {
        wrong: "Próba odzyskiwania się nie powiodła",
        over: "Próba odzyskiwania znów działa",
        hint: "Niektóre pliki z najnowszej kopii nie wróciły takie, jakie zostały zapisane. Przyczynę pokazuje zadanie w interfejsie WWW. Zrób nową kopię i powtórz próbę.",
    },
    untried: Words {
        wrong: "Trzy razy z rzędu nie udało się sprawdzić kopii",
        over: "Kopię można znów sprawdzać",
        hint: "Próba odzyskiwania nie była możliwa. To nie znaczy, że kopia jest uszkodzona. Przyczynę pokazuje zadanie w interfejsie WWW, na przykład za mało wolnego miejsca na komputerze.",
    },
    quota: Words {
        wrong: "Kopie komputera zajmują co najmniej 80 % jego limitu",
        over: "Kopie komputera są znów wyraźnie poniżej jego limitu",
        hint: "Po osiągnięciu limitu nie zaczyna się żadna nowa kopia tego komputera. Zwiększ limit albo usuń niepotrzebne kopie.",
    },
    emptied: Words {
        wrong: "Folder zadania jest pusty: w poprzedniej kopii miał pliki, a teraz nie ma żadnego",
        over: "Folder znów ma pliki albo ostrzeżenie zostało odrzucone",
        hint: "Sprawdź, czy pliki nie zostały przeniesione i czy nie brakuje dysku. Starsze kopie nadal je mają, dopóki nie usunie ich retencja.",
    },
    still: Words {
        wrong: "Zadanie od tygodni nie znajduje nic nowego, choć wcześniej prawie zawsze coś było",
        over: "Zadanie znów znalazło coś nowego albo ostrzeżenie zostało odrzucone",
        hint: "Sprawdź, czy nie zapisujesz teraz plików w innym folderze, i dodaj go do zadania.",
    },
    newer: Words {
        wrong: "Jest nowsza wersja serwera",
        over: "Serwer jest aktualny",
        hint: "Interfejs WWW pokazuje wersję i polecenia do aktualizacji. Nic nie aktualizuje się samo.",
    },
    drill: Words {
        wrong: "Czas na ćwiczenie awaryjne",
        over: "Ćwiczenie awaryjne jest zakończone",
        hint: "Przejdź jego pięć kroków w interfejsie WWW. Zajmuje to kilka minut i pokazuje, czy w razie potrzeby wszystko jest pod ręką.",
    },
    lowering: Words {
        wrong: "Ktoś poprosił o krótszy okres ochronny kopii",
        over: "Krótszy okres ochronny już obowiązuje albo został wycofany",
        hint: "Jeśli to nie ty, wycofaj go w ustawieniach interfejsu WWW i zmień hasło. Dopóki nie minie obecny okres, żadnej kopii nie można usunąć wcześniej.",
    },
    jumped: Words {
        wrong: "Zegar serwera przeskoczył o ponad dobę",
        over: "Zegar serwera znów chodzi równo",
        hint: "Sprawdź datę i godzinę serwera. Okres ochronny nie zależy od tego zegara, ale harmonogramy i czasy kopii tak.",
    },
    raised: Words {
        wrong: "Ktoś wydłużył okres ochronny kopii",
        over: "Dłuższy okres ochronny obowiązuje",
        hint: "Jeśli to nie ty, zmień hasło. Dłuższy okres obowiązuje od razu: dopóki nie minie, nikt nie może usunąć kopii wcześniej, nawet ty.",
    },
    code: Words {
        wrong: "Ktoś utworzył kod dla pendrive'a ratunkowego komputera",
        over: "Kod dla pendrive'a ratunkowego komputera nie jest już ważny",
        hint: "Z tym kodem pendrive ratunkowy może odczytać wszystkie obrazy komputera. Jeśli to nie ty, zmień hasło: to od razu kończy dostęp.",
    },
    used: Words {
        wrong: "Pendrive ratunkowy użył kodu",
        over: "Dostęp pendrive'a ratunkowego się zakończył",
        hint: "Od teraz może odczytywać wszystkie obrazy komputera, najwyżej przez 7 dni. Jeśli przez 24 godziny niczego nie odczyta, jego dostęp się skończy. Jego adres jest widoczny w Dzienniku w interfejsie WWW. Jeśli to nie ty, zmień hasło: to od razu kończy dostęp.",
    },
    guessed: Words {
        wrong: "Ktoś zna hasło i zgaduje kod drugiego kroku",
        over: "Nikt inny nie zna już hasła",
        hint: "Hasło było prawidłowe, kilka kodów po nim było błędnych. Jeśli to nie ty, ustaw teraz nowe hasło. Kolejne próby muszą czekać coraz dłużej.",
    },
    joined: Words {
        wrong: "Dodano użytkownika lub zaproszono go ponownie",
        over: "Usunięto użytkownika",
        hint: "Kto ma link z zaproszeniem, widzi komputery udostępnione temu użytkownikowi. Jeśli to nie ty, usuń użytkownika i zmień hasło.",
    },
    deleted: Words {
        wrong: "Usunięto kopie w interfejsie WWW",
        over: "Kopie znów są dostępne",
        hint: "Jeśli to nie ty, zmień hasło i sprawdź w interfejsie WWW, co jeszcze się stało. Druga kopia zachowuje usunięte dane przez ustawioną tam liczbę dni.",
    },
    weakened: Words {
        wrong: "Osłabiono ochronę przez drugą kopię",
        over: "Druga kopia chroni jak wcześniej",
        hint: "Ma inne miejsce, jest wyłączona albo zachowuje usunięte kopie przez mniej dni. Mniejsza liczba dni obowiązuje dopiero po upływie dotychczasowej. Jeśli to nie ty, przywróć ją w ustawieniach interfejsu WWW i zmień hasło.",
    },
    less: Words {
        wrong: "Komputer jest chroniony słabiej niż wcześniej",
        over: "Komputer jest chroniony jak wcześniej",
        hint: "Zadanie zachowuje mniej kopii, obejmuje mniej plików, działa znacznie rzadziej, straciło lub zmieniło program albo jest wyłączone, lub odebrano dostęp komputerowi. Jeśli to nie ty, przywróć to w interfejsie WWW i zmień hasło.",
    },
    unlocked: Words {
        wrong: "Odblokowano użytkownika lub nie potrzebuje on już kodu",
        over: "Użytkownik jest znowu zablokowany",
        hint: "Ktoś z dostępem administratora odblokował użytkownika albo usunął drugi krok jego logowania. Jeśli to nie ty, zablokuj użytkownika i zmień hasło.",
    },
    connected: Words {
        wrong: "Połączono nowy komputer",
        over: "Komputer został usunięty",
        hint: "Może zapisywać kopie na tym serwerze i zapełnić jego miejsce, ale nie widzi kopii innych komputerów. Jeśli to nie ty, usuń go w interfejsie WWW i zmień hasło.",
    },
    trials_off: Words {
        wrong: "Wyłączono regularne próby odzyskiwania",
        over: "Regularne próby odzyskiwania są znowu włączone",
        hint: "Nic już samo nie sprawdza, czy kopie da się odzyskać. Jeśli to nie ty, włącz próby ponownie w ustawieniach interfejsu WWW i zmień hasło.",
    },
    passkey_added: Words {
        wrong: "Dodano klucz dostępu",
        over: "Dodano klucz dostępu",
        hint: "Od teraz loguje bez hasła. Jeśli to nie ty ani osoba, która jest tu podana, zmień hasło: to usuwa wszystkie klucze dostępu. Użytkownikowi wyślij nowe zaproszenie.",
    },
    shared: Words {
        wrong: "Utworzono link do pliku lub folderu",
        over: "Utworzono link do pliku lub folderu",
        hint: "Każdy, kto ma link, dostanie ten plik lub folder bez konta. Jeśli to nie ty, zakończ link w ustawieniach w sekcji „Udostępnione linki” i zmień hasło.",
    },
    silenced: Words {
        wrong: "Zmieniono ustawienia powiadomień",
        over: "Ustawienia powiadomień pozostają bez zmian",
        hint: "Możliwe, że nie będą tu już przychodzić powiadomienia albo tylko część z nich. Jeśli to nie ty, sprawdź powiadomienia i okres ochronny w ustawieniach interfejsu WWW i zmień hasło.",
    },
    paused: "Kopie tego komputera są wstrzymane. Dopóki nie wznowisz ich w interfejsie albo na komputerze, nie będzie nowej.",
    report: ReportWords {
        title: "Tygodniowy raport o kopiach",
        week: "Kopie z ostatnich 7 dni",
        good: "Dobre",
        gaps: "Z brakami",
        failed: "Nieudane",
        newest: "Najnowsza kopia",
        never: "nigdy",
        overdue: "Zaległe",
        paused: "Kopie są wstrzymane",
        stored: "Zajęte miejsce",
        grown: "w 7 dni",
        checked: "Ostatnie sprawdzenie magazynu",
        copied: "Pełna druga kopia",
        off: "nie skonfigurowano",
        comma: true,
    },
};

const PT: Texts = Texts {
    device: "Computador",
    job: "Tarefa",
    member: "Utilizador",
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
    warned: Words {
        wrong: "Uma cópia de segurança terminou com um aviso",
        over: "A cópia de segurança volta a terminar sem avisos",
        hint: "Todos os ficheiros estão na cópia. Mas o programa seguinte falhou ou um ficheiro mudou enquanto era lido. Abre a execução na interface web para veres o que foi.",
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
    tried: Words {
        wrong: "Um teste de recuperação falhou",
        over: "O teste de recuperação volta a funcionar",
        hint: "Alguns ficheiros da cópia mais recente não voltaram tal como foram guardados. A tarefa na interface web mostra o motivo. Faz uma nova cópia e repete o teste.",
    },
    untried: Words {
        wrong: "Não foi possível verificar a cópia três vezes seguidas",
        over: "A cópia pode ser verificada de novo",
        hint: "O teste de recuperação não foi possível. Isso não significa que a cópia esteja danificada. A tarefa na interface web mostra o motivo, por exemplo, pouco espaço livre no computador.",
    },
    quota: Words {
        wrong: "As cópias de um computador ocupam pelo menos 80 % do seu limite",
        over: "As cópias do computador estão de novo claramente abaixo do seu limite",
        hint: "Ao chegar ao limite, não começa nenhuma cópia nova deste computador. Aumenta o limite ou elimina cópias de que não precisas.",
    },
    emptied: Words {
        wrong: "Uma pasta de uma tarefa está vazia: na cópia anterior tinha ficheiros e agora não tem nenhum",
        over: "A pasta volta a ter ficheiros ou o aviso foi dispensado",
        hint: "Vê se os ficheiros foram movidos ou se falta uma unidade. As cópias mais antigas ainda os têm, até a retenção as eliminar.",
    },
    still: Words {
        wrong: "Uma tarefa não encontra nada de novo há semanas, embora antes houvesse algo quase sempre",
        over: "A tarefa voltou a encontrar algo novo ou o aviso foi dispensado",
        hint: "Verifica se agora guardas os teus ficheiros noutra pasta e adiciona-a à tarefa.",
    },
    newer: Words {
        wrong: "Há uma versão mais recente do servidor",
        over: "O servidor está atualizado",
        hint: "A interface web mostra a versão e os comandos para atualizar. Nada se atualiza sozinho.",
    },
    drill: Words {
        wrong: "Está na altura do exercício de emergência",
        over: "O exercício de emergência está concluído",
        hint: "Segue os cinco passos na interface web. Demora alguns minutos e mostra se tudo está à mão quando precisares.",
    },
    lowering: Words {
        wrong: "Alguém pediu um período de proteção mais curto para as cópias",
        over: "O período de proteção mais curto está em vigor ou foi retirado",
        hint: "Se não foste tu, retira-o nas definições da interface web e muda a tua palavra-passe. Até terminar o período atual, nenhuma cópia pode ser eliminada mais cedo.",
    },
    jumped: Words {
        wrong: "O relógio do servidor saltou mais de um dia",
        over: "O relógio do servidor volta a andar de forma regular",
        hint: "Verifica a data e a hora do servidor. O período de proteção não depende desse relógio, mas os horários e as horas das cópias sim.",
    },
    raised: Words {
        wrong: "Alguém prolongou o período de proteção das cópias",
        over: "O período de proteção mais longo está em vigor",
        hint: "Se não foste tu, muda a tua palavra-passe. O período mais longo aplica-se de imediato: até terminar, ninguém pode eliminar uma cópia mais cedo, nem tu.",
    },
    code: Words {
        wrong: "Alguém criou um código para a pen de arranque de um computador",
        over: "O código para a pen de arranque do computador já não é válido",
        hint: "Com este código, uma pen de arranque pode ler todas as imagens do computador. Se não foste tu, muda a tua palavra-passe: isso termina o acesso de imediato.",
    },
    used: Words {
        wrong: "Uma pen de arranque usou o código",
        over: "O acesso da pen de arranque terminou",
        hint: "A partir de agora pode ler todas as imagens do computador, durante 7 dias no máximo. Se não ler nada durante 24 horas, o acesso dela termina. O endereço dela está no Registo de atividade da interface web. Se não foste tu, muda a tua palavra-passe: isso termina o acesso de imediato.",
    },
    guessed: Words {
        wrong: "Alguém sabe uma palavra-passe e tenta adivinhar o código do segundo passo",
        over: "Mais ninguém sabe a palavra-passe",
        hint: "A palavra-passe estava certa, vários códigos depois estavam errados. Se não foste tu, define já uma nova palavra-passe. As tentativas seguintes têm de esperar cada vez mais.",
    },
    joined: Words {
        wrong: "Um utilizador foi adicionado ou convidado de novo",
        over: "O utilizador foi removido",
        hint: "Quem tiver a ligação do convite vê os computadores partilhados com este utilizador. Se não foste tu, remove o utilizador e muda a tua palavra-passe.",
    },
    deleted: Words {
        wrong: "Foram eliminadas cópias na interface web",
        over: "As cópias estão de volta",
        hint: "Se não foste tu, muda a tua palavra-passe e vê na interface web o que mais aconteceu. A segunda cópia guarda o que foi eliminado durante os dias lá definidos.",
    },
    weakened: Words {
        wrong: "A proteção da segunda cópia foi reduzida",
        over: "A segunda cópia protege como antes",
        hint: "Tem outro destino, está desligada ou guarda o que foi eliminado durante menos dias. Os dias mais curtos só contam depois de passarem os anteriores. Se não foste tu, repõe-na nas definições da interface web e muda a tua palavra-passe.",
    },
    less: Words {
        wrong: "Um computador está menos protegido do que antes",
        over: "O computador está protegido como antes",
        hint: "Uma tarefa guarda menos cópias, inclui menos ficheiros, é executada muito menos vezes, perdeu ou mudou um programa ou está desligada, ou o acesso de um computador foi retirado. Se não foste tu, repõe tudo na interface web e muda a tua palavra-passe.",
    },
    unlocked: Words {
        wrong: "Um utilizador foi desbloqueado ou já não precisa de código",
        over: "O utilizador está de novo bloqueado",
        hint: "Alguém com acesso de administrador desbloqueou o utilizador ou removeu o segundo passo do início de sessão dele. Se não foste tu, bloqueia o utilizador e muda a tua palavra-passe.",
    },
    connected: Words {
        wrong: "Foi ligado um novo computador",
        over: "O computador foi removido",
        hint: "Pode guardar cópias neste servidor e encher o seu armazenamento, mas não vê as cópias de outros computadores. Se não foste tu, elimina-o na interface web e muda a tua palavra-passe.",
    },
    trials_off: Words {
        wrong: "Os testes de recuperação regulares foram desligados",
        over: "Os testes de recuperação regulares estão ligados de novo",
        hint: "Já não se verifica automaticamente se as cópias podem ser recuperadas. Se não foste tu, volta a ligá-los nas definições da interface web e muda a tua palavra-passe.",
    },
    passkey_added: Words {
        wrong: "Foi adicionada uma chave de acesso",
        over: "Foi adicionada uma chave de acesso",
        hint: "A partir de agora inicia sessão sem palavra-passe. Se não foste tu nem a pessoa aqui indicada, muda a palavra-passe: isso remove todas as chaves de acesso. A um utilizador envia um novo convite.",
    },
    shared: Words {
        wrong: "Foi criada uma ligação para um ficheiro ou uma pasta",
        over: "Foi criada uma ligação para um ficheiro ou uma pasta",
        hint: "Quem tiver a ligação recebe esse ficheiro ou essa pasta sem conta. Se não foste tu, termina a ligação nas definições, em \"Ligações partilhadas\", e muda a palavra-passe.",
    },
    silenced: Words {
        wrong: "As definições das notificações foram alteradas",
        over: "As definições das notificações ficam como estão",
        hint: "Talvez deixem de chegar aqui notificações, ou cheguem só algumas. Se não foste tu, verifica as notificações e o período de proteção nas definições da interface web e muda a tua palavra-passe.",
    },
    paused: "As cópias deste computador estão em pausa. Até as retomares na interface web ou no computador, não haverá nenhuma nova.",
    report: ReportWords {
        title: "Relatório semanal das cópias",
        week: "Cópias dos últimos 7 dias",
        good: "Boas",
        gaps: "Com falhas",
        failed: "Falhadas",
        newest: "Cópia mais recente",
        never: "nunca",
        overdue: "Em atraso",
        paused: "As cópias estão em pausa",
        stored: "Espaço usado",
        grown: "em 7 dias",
        checked: "Última verificação do armazenamento",
        copied: "Segunda cópia completa",
        off: "não configurada",
        comma: true,
    },
};

const RU: Texts = Texts {
    device: "Компьютер",
    job: "Задание",
    member: "Пользователь",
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
    warned: Words {
        wrong: "Резервное копирование завершилось с предупреждением",
        over: "Резервное копирование снова завершается без предупреждений",
        hint: "Все файлы есть в резервной копии. Но программа после копирования завершилась с ошибкой, или какой-то файл изменился во время чтения. Открой этот запуск в веб-интерфейсе, чтобы увидеть, что именно.",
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
    tried: Words {
        wrong: "Проверка восстановления не удалась",
        over: "Проверка восстановления снова работает",
        hint: "Некоторые файлы из последней копии восстановились не такими, какими были сохранены. Причина указана в задании в веб-интерфейсе. Сделай новую копию и повтори проверку.",
    },
    untried: Words {
        wrong: "Копию не удалось проверить три раза подряд",
        over: "Копию снова можно проверять",
        hint: "Проверка восстановления была невозможна. Это не значит, что копия повреждена. Причина указана в задании в веб-интерфейсе, например мало свободного места на компьютере.",
    },
    quota: Words {
        wrong: "Копии компьютера занимают не меньше 80 % его предела места",
        over: "Копии компьютера снова заметно ниже его предела места",
        hint: "Когда предел достигнут, новые копии этого компьютера не начинаются. Увеличь его или удали ненужные копии.",
    },
    emptied: Words {
        wrong: "Папка задания пуста: в предыдущей копии в ней были файлы, а теперь нет ни одного",
        over: "В папке снова есть файлы, или предупреждение отклонено",
        hint: "Проверь, не перемещены ли файлы и не отключён ли диск. В более старых копиях они ещё есть, пока их не удалит срок хранения.",
    },
    still: Words {
        wrong: "Задание уже несколько недель не находит ничего нового, хотя раньше почти всегда что-то было",
        over: "Задание снова нашло что-то новое, или предупреждение отклонено",
        hint: "Проверь, не сохраняешь ли ты теперь файлы в другой папке, и добавь её в задание.",
    },
    newer: Words {
        wrong: "Есть более новая версия сервера",
        over: "Сервер обновлён",
        hint: "Веб-интерфейс показывает версию и команды для обновления. Само ничего не обновляется.",
    },
    drill: Words {
        wrong: "Пора провести аварийную тренировку",
        over: "Аварийная тренировка завершена",
        hint: "Пройди её пять шагов в веб-интерфейсе. Это займёт несколько минут и покажет, всё ли под рукой на случай беды.",
    },
    lowering: Words {
        wrong: "Кто-то запросил более короткий срок защиты копий",
        over: "Более короткий срок защиты уже действует или отменён",
        hint: "Если это был не ты, отмени запрос в настройках веб-интерфейса и смени пароль. Пока не истечёт нынешний срок, ни одну копию нельзя удалить раньше.",
    },
    jumped: Words {
        wrong: "Часы сервера сдвинулись больше чем на сутки",
        over: "Часы сервера снова идут ровно",
        hint: "Проверь дату и время на сервере. Срок защиты не зависит от этих часов, а расписания и время копий зависят.",
    },
    raised: Words {
        wrong: "Кто-то увеличил срок защиты копий",
        over: "Более длинный срок защиты действует",
        hint: "Если это был не ты, смени пароль. Более длинный срок действует сразу: пока он не истечёт, никто не может удалить копию раньше, даже ты.",
    },
    code: Words {
        wrong: "Кто-то создал код для загрузочной флешки компьютера",
        over: "Код для загрузочной флешки компьютера больше не действует",
        hint: "С этим кодом загрузочная флешка может прочитать все образы компьютера. Если это был не ты, смени пароль: доступ сразу прекратится.",
    },
    used: Words {
        wrong: "Загрузочная флешка использовала код",
        over: "Доступ загрузочной флешки завершён",
        hint: "С этого момента она может читать все образы компьютера, но не дольше 7 дней. Если она 24 часа ничего не читает, её доступ заканчивается. Её адрес указан в журнале действий в веб-интерфейсе. Если это был не ты, смени пароль: доступ сразу прекратится.",
    },
    guessed: Words {
        wrong: "Кто-то знает пароль и подбирает код второго шага",
        over: "Пароль больше никто не знает",
        hint: "Пароль был верным, а несколько кодов после него неверными. Если это был не ты, сразу задай новый пароль. Следующие попытки должны ждать всё дольше.",
    },
    joined: Words {
        wrong: "Пользователь добавлен или приглашён заново",
        over: "Пользователь удалён",
        hint: "У кого есть ссылка из приглашения, тот видит компьютеры, доступные этому пользователю. Если это был не ты, удали пользователя и смени пароль.",
    },
    deleted: Words {
        wrong: "В веб-интерфейсе удалены копии",
        over: "Копии снова на месте",
        hint: "Если это был не ты, смени пароль и посмотри в веб-интерфейсе, что ещё произошло. Вторая копия хранит удалённое столько дней, сколько там задано.",
    },
    weakened: Words {
        wrong: "Защита второй копией ослаблена",
        over: "Вторая копия защищает как раньше",
        hint: "У неё другое место, она выключена или хранит удалённое меньше дней. Меньший срок начнёт действовать, только когда пройдёт прежний. Если это был не ты, верни всё в настройках веб-интерфейса и смени пароль.",
    },
    less: Words {
        wrong: "Компьютер защищён хуже, чем раньше",
        over: "Компьютер защищён как раньше",
        hint: "Задание хранит меньше копий, охватывает меньше файлов, выполняется намного реже, лишилось программы или получило другую либо выключено, либо у компьютера отозван доступ. Если это был не ты, верни всё в веб-интерфейсе и смени пароль.",
    },
    unlocked: Words {
        wrong: "Пользователь разблокирован или ему больше не нужен код",
        over: "Пользователь снова заблокирован",
        hint: "Кто-то с доступом администратора разблокировал пользователя или убрал второй шаг его входа. Если это был не ты, заблокируй пользователя и смени пароль.",
    },
    connected: Words {
        wrong: "Подключён новый компьютер",
        over: "Компьютер удалён",
        hint: "Он может сохранять копии на этом сервере и заполнить его хранилище, но не видит копий других компьютеров. Если это был не ты, удали его в веб-интерфейсе и смени пароль.",
    },
    trials_off: Words {
        wrong: "Регулярные проверки восстановления выключены",
        over: "Регулярные проверки восстановления снова включены",
        hint: "Больше не проверяется автоматически, можно ли вернуть файлы из копий. Если это был не ты, снова включи проверки в настройках веб-интерфейса и смени пароль.",
    },
    passkey_added: Words {
        wrong: "Добавлен ключ доступа",
        over: "Добавлен ключ доступа",
        hint: "Теперь с ним можно войти без пароля. Если это был не ты и не тот, кто здесь указан, смени пароль: это удалит все ключи доступа. Пользователю отправь новое приглашение.",
    },
    shared: Words {
        wrong: "Создана ссылка на файл или папку",
        over: "Создана ссылка на файл или папку",
        hint: "Любой, у кого есть ссылка, получит этот файл или папку без учётной записи. Если это был не ты, отключи ссылку в настройках в разделе «Открытые ссылки» и смени пароль.",
    },
    silenced: Words {
        wrong: "Настройки уведомлений изменены",
        over: "Настройки уведомлений остаются прежними",
        hint: "Возможно, сюда больше не будут приходить уведомления или будет приходить только часть. Если это был не ты, проверь уведомления и срок защиты в настройках веб-интерфейса и смени пароль.",
    },
    paused: "Копирование этого компьютера приостановлено. Пока ты не продолжишь его в веб-интерфейсе или на компьютере, новых копий не будет.",
    report: ReportWords {
        title: "Еженедельный отчёт о копиях",
        week: "Копии за последние 7 дней",
        good: "Хорошие",
        gaps: "С пропусками",
        failed: "Неудачные",
        newest: "Самая новая копия",
        never: "ещё не было",
        overdue: "Просрочено",
        paused: "Копирование приостановлено",
        stored: "Занято места",
        grown: "за 7 дней",
        checked: "Последняя проверка хранилища",
        copied: "Вторая копия полная",
        off: "не настроена",
        comma: true,
    },
};

const TR: Texts = Texts {
    device: "Bilgisayar",
    job: "Görev",
    member: "Kullanıcı",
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
    warned: Words {
        wrong: "Bir yedekleme uyarıyla bitti",
        over: "Yedekleme yeniden uyarısız bitiyor",
        hint: "Tüm dosyalar yedekte. Ancak yedekten sonraki program başarısız oldu ya da bir dosya okunurken değişti. Hangisi olduğunu görmek için web arayüzünde bu çalıştırmayı aç.",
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
    tried: Words {
        wrong: "Geri alma denemesi başarısız oldu",
        over: "Geri alma denemesi yeniden çalışıyor",
        hint: "En yeni yedekteki bazı dosyalar yedeklendikleri gibi geri gelmedi. Nedeni web arayüzündeki görevde yazar. Yeni bir yedek al ve yeniden dene.",
    },
    untried: Words {
        wrong: "Yedek art arda üç kez denetlenemedi",
        over: "Yedek yeniden denetlenebiliyor",
        hint: "Geri alma denemesi yapılamadı. Bu, yedeğin bozuk olduğu anlamına gelmez. Nedeni web arayüzündeki görevde yazar, örneğin bilgisayarda yeterli boş alan olmaması.",
    },
    quota: Words {
        wrong: "Bir bilgisayarın yedekleri sınırının en az %80'ini kullanıyor",
        over: "Bilgisayarın yedekleri yeniden sınırının epey altında",
        hint: "Sınıra ulaşılınca bu bilgisayarın yeni yedeği başlamaz. Sınırı yükselt ya da gereksiz yedekleri sil.",
    },
    emptied: Words {
        wrong: "Bir görevin klasörü boş: önceki yedekte dosyaları vardı, şimdi hiç yok",
        over: "Klasörde yeniden dosya var ya da uyarı kapatıldı",
        hint: "Dosyaların taşınıp taşınmadığına ya da bir sürücünün eksik olup olmadığına bak. Eski yedeklerde, saklama süresi onları silene kadar hâlâ duruyorlar.",
    },
    still: Words {
        wrong: "Bir görev haftalardır yeni bir şey bulmuyor, oysa eskiden neredeyse her seferinde bir şey vardı",
        over: "Görev yeniden yeni bir şey buldu ya da uyarı kapatıldı",
        hint: "Dosyalarını artık başka bir klasöre kaydedip kaydetmediğini kontrol et ve o klasörü göreve ekle.",
    },
    newer: Words {
        wrong: "Sunucunun daha yeni bir sürümü var",
        over: "Sunucu güncel",
        hint: "Web arayüzü sürümü ve güncelleme komutlarını gösterir. Hiçbir şey kendiliğinden güncellenmez.",
    },
    drill: Words {
        wrong: "Acil durum tatbikatının zamanı geldi",
        over: "Acil durum tatbikatı tamamlandı",
        hint: "Web arayüzünde beş adımını uygula. Birkaç dakika sürer ve gerektiğinde her şeyin hazır olup olmadığını gösterir.",
    },
    lowering: Words {
        wrong: "Biri yedekler için daha kısa bir koruma süresi istedi",
        over: "Daha kısa koruma süresi yürürlükte ya da geri alındı",
        hint: "Bunu sen yapmadıysan web arayüzündeki ayarlardan geri al ve parolanı değiştir. Şu anki süre dolana kadar hiçbir yedek daha erken silinemez.",
    },
    jumped: Words {
        wrong: "Sunucunun saati bir günden fazla atladı",
        over: "Sunucunun saati yeniden düzgün ilerliyor",
        hint: "Sunucunun tarihini ve saatini kontrol et. Koruma süresi bu saate bağlı değil, ama zamanlamalar ve yedeklerin saatleri bağlı.",
    },
    raised: Words {
        wrong: "Biri yedeklerin koruma süresini uzattı",
        over: "Daha uzun koruma süresi yürürlükte",
        hint: "Bunu sen yapmadıysan parolanı değiştir. Daha uzun süre hemen geçerli olur: dolana kadar hiç kimse, sen bile, bir yedeği daha erken silemez.",
    },
    code: Words {
        wrong: "Biri bir bilgisayarın kurtarma belleği için kod oluşturdu",
        over: "Bilgisayarın kurtarma belleği için kod artık geçerli değil",
        hint: "Bu kodla bir kurtarma belleği bilgisayarın tüm kalıplarını okuyabilir. Bunu sen yapmadıysan parolanı değiştir: erişim hemen sona erer.",
    },
    used: Words {
        wrong: "Bir kurtarma belleği kodu kullandı",
        over: "Kurtarma belleğinin erişimi sona erdi",
        hint: "Artık bilgisayarın tüm kalıplarını en fazla 7 gün boyunca okuyabilir. 24 saat boyunca hiçbir şey okumazsa erişimi sona erer. Adresi web arayüzündeki etkinlik kaydında görünür. Bunu sen yapmadıysan parolanı değiştir: erişim hemen sona erer.",
    },
    guessed: Words {
        wrong: "Biri bir parolayı biliyor ve ikinci adımın kodunu tahmin ediyor",
        over: "Parolayı artık başka kimse bilmiyor",
        hint: "Parola doğruydu, ardından gelen birkaç kod yanlıştı. Bunu sen yapmadıysan hemen yeni bir parola belirle. Sonraki denemeler giderek daha uzun beklemek zorunda.",
    },
    joined: Words {
        wrong: "Bir kullanıcı eklendi veya yeniden davet edildi",
        over: "Kullanıcı kaldırıldı",
        hint: "Davet bağlantısına sahip olan herkes bu kullanıcıyla paylaşılan bilgisayarları görür. Bunu sen yapmadıysan kullanıcıyı kaldır ve parolanı değiştir.",
    },
    deleted: Words {
        wrong: "Web arayüzünde yedekler silindi",
        over: "Yedekler yeniden yerinde",
        hint: "Bunu sen yapmadıysan parolanı değiştir ve başka neler olduğuna web arayüzünde bak. İkinci kopya, silinenleri orada ayarlanan gün sayısı kadar saklar.",
    },
    weakened: Words {
        wrong: "İkinci kopyanın sağladığı koruma azaltıldı",
        over: "İkinci kopya önceki gibi koruyor",
        hint: "Yeri değişti, kapatıldı veya silinen yedekleri daha az gün saklıyor. Daha kısa süre ancak önceki süre dolunca geçerli olur. Bunu sen yapmadıysan web arayüzündeki ayarlardan geri al ve parolanı değiştir.",
    },
    less: Words {
        wrong: "Bir bilgisayar öncekinden daha az korunuyor",
        over: "Bilgisayar önceki gibi korunuyor",
        hint: "Bir görev daha az yedek saklıyor, daha az dosya içeriyor, çok daha seyrek çalışıyor, bir programı kaldırıldı veya değiştirildi veya kapatıldı ya da bir bilgisayarın erişimi kaldırıldı. Bunu sen yapmadıysan web arayüzünden geri al ve parolanı değiştir.",
    },
    unlocked: Words {
        wrong: "Bir kullanıcının kilidi açıldı veya artık koda ihtiyacı yok",
        over: "Kullanıcı yeniden kilitli",
        hint: "Yönetici erişimi olan biri kullanıcının kilidini açtı veya oturum açmasının ikinci adımını kaldırdı. Bunu sen yapmadıysan kullanıcıyı kilitle ve parolanı değiştir.",
    },
    connected: Words {
        wrong: "Yeni bir bilgisayar bağlandı",
        over: "Bilgisayar kaldırıldı",
        hint: "Bu sunucuya yedek alabilir ve depolama alanını doldurabilir, ancak diğer bilgisayarların yedeklerini görmez. Bunu sen yapmadıysan web arayüzünden sil ve parolanı değiştir.",
    },
    trials_off: Words {
        wrong: "Düzenli geri alma denemeleri kapatıldı",
        over: "Düzenli geri alma denemeleri yeniden açık",
        hint: "Yedeklerin geri alınıp alınamadığı artık kendiliğinden denetlenmiyor. Bunu sen yapmadıysan denemeleri web arayüzünün ayarlarından yeniden aç ve parolanı değiştir.",
    },
    passkey_added: Words {
        wrong: "Bir geçiş anahtarı eklendi",
        over: "Bir geçiş anahtarı eklendi",
        hint: "Bundan sonra parola olmadan oturum açar. Bunu sen ya da burada adı geçen kişi yapmadıysa parolayı değiştir: böylece bütün geçiş anahtarları silinir. Bir kullanıcıya yeni bir davet gönder.",
    },
    shared: Words {
        wrong: "Bir dosya ya da klasör için bağlantı oluşturuldu",
        over: "Bir dosya ya da klasör için bağlantı oluşturuldu",
        hint: "Bağlantıya sahip olan herkes bu dosyayı ya da klasörü hesapsız alır. Bunu sen yapmadıysan ayarlarda \"Paylaşılan bağlantılar\" altında bağlantıyı sonlandır ve parolayı değiştir.",
    },
    silenced: Words {
        wrong: "Bildirim ayarları değiştirildi",
        over: "Bildirim ayarları olduğu gibi kalıyor",
        hint: "Buraya artık bildirim gelmeyebilir ya da yalnızca bir kısmı gelebilir. Bunu sen yapmadıysan web arayüzündeki ayarlardan bildirimleri ve koruma süresini kontrol et ve parolanı değiştir.",
    },
    paused: "Bu bilgisayarın yedeklemeleri duraklatıldı. Web arayüzünde ya da bilgisayarda devam ettirene kadar yeni yedek olmayacak.",
    report: ReportWords {
        title: "Haftalık yedek raporu",
        week: "Son 7 günün yedekleri",
        good: "İyi",
        gaps: "Eksikli",
        failed: "Başarısız",
        newest: "En yeni yedek",
        never: "hiç",
        overdue: "Gecikmiş",
        paused: "Yedeklemeler duraklatıldı",
        stored: "Kullanılan alan",
        grown: "7 günde",
        checked: "Deponun son denetimi",
        copied: "İkinci kopya tamamlandı",
        off: "ayarlanmadı",
        comma: true,
    },
};

const ZH: Texts = Texts {
    device: "电脑",
    job: "任务",
    member: "用户",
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
    warned: Words {
        wrong: "备份结束时有警告",
        over: "备份重新正常结束，没有警告",
        hint: "所有文件都在备份中。但备份后的程序失败了，或者有文件在读取时发生了变化。请在网页界面中打开该次运行查看具体情况。",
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
    tried: Words {
        wrong: "还原测试失败",
        over: "还原测试已恢复正常",
        hint: "最新备份中的一些文件恢复后与备份时不一致。原因请查看网页界面中的任务。请创建新的备份，然后再试一次。",
    },
    untried: Words {
        wrong: "连续三次无法检查备份",
        over: "又可以检查备份了",
        hint: "未能进行还原测试。这并不表示备份已损坏。原因请查看网页界面中的任务，例如电脑的可用空间不足。",
    },
    quota: Words {
        wrong: "电脑的备份已用到其上限的 80 % 以上",
        over: "电脑的备份又明显低于其上限了",
        hint: "达到上限后，这台电脑不会再开始新的备份。请提高上限或删除不需要的备份。",
    },
    emptied: Words {
        wrong: "任务中的一个文件夹是空的：上一次备份时有文件，现在一个也没有",
        over: "该文件夹又有文件了，或警告已被忽略",
        hint: "请检查文件是否被移动，或是否缺少驱动器。较早的备份中仍有这些文件，直到保留规则将其删除。",
    },
    still: Words {
        wrong: "一个任务已有数周没有发现新内容，而以前几乎每次都有",
        over: "该任务又发现了新内容，或警告已被忽略",
        hint: "请检查你现在是否把文件保存到了别的文件夹，并将其加入任务。",
    },
    newer: Words {
        wrong: "服务器有新版本",
        over: "服务器已是最新版本",
        hint: "网页界面会显示版本和更新命令。不会自动更新。",
    },
    drill: Words {
        wrong: "该进行应急演练了",
        over: "应急演练已完成",
        hint: "请在网页界面中完成五个步骤。只需几分钟，即可确认需要时一切就绪。",
    },
    lowering: Words {
        wrong: "有人申请缩短备份的锁定期",
        over: "较短的锁定期已生效或已撤回",
        hint: "如果不是你本人操作，请在网页界面的设置中撤回并更改密码。在当前锁定期结束之前，任何备份都不能提前删除。",
    },
    jumped: Words {
        wrong: "服务器的时钟跳变超过一天",
        over: "服务器的时钟已恢复平稳运行",
        hint: "请检查服务器的日期和时间。锁定期不依赖这个时钟，但计划和备份的时间依赖它。",
    },
    raised: Words {
        wrong: "有人延长了备份的锁定期",
        over: "较长的锁定期已生效",
        hint: "如果不是你本人操作，请更改密码。较长的锁定期立即生效：在它结束之前，任何人都不能提前删除备份，包括你自己。",
    },
    code: Words {
        wrong: "有人为一台电脑生成了启动 U 盘的代码",
        over: "该电脑的启动 U 盘代码已失效",
        hint: "使用此代码，启动 U 盘可以读取该电脑的所有映像。如果不是你本人操作，请更改密码：访问会立即终止。",
    },
    used: Words {
        wrong: "启动 U 盘已使用代码",
        over: "启动 U 盘的访问已结束",
        hint: "从现在起，它可以读取该电脑的所有映像，最长 7 天。如果 24 小时内没有读取任何内容，其访问权限就会终止。其地址可在网页界面的“活动记录”中查看。如果不是你本人操作，请更改密码：访问会立即终止。",
    },
    guessed: Words {
        wrong: "有人知道密码，并在猜测第二步的代码",
        over: "已没有其他人知道密码",
        hint: "密码正确，但随后多次输入了错误的代码。如果不是你本人操作，请立即设置新密码。之后的尝试需要等待越来越长的时间。",
    },
    joined: Words {
        wrong: "添加或重新邀请了一个用户",
        over: "该用户已被移除",
        hint: "拥有邀请链接的人可以看到与该用户共享的电脑。如果不是你本人操作，请移除该用户并更改密码。",
    },
    deleted: Words {
        wrong: "在网页界面中删除了备份",
        over: "备份已恢复",
        hint: "如果不是你本人操作，请更改密码，并在网页界面中查看还发生了什么。第二份副本会按设定的天数保留已删除的备份。",
    },
    weakened: Words {
        wrong: "第二份副本的保护已减弱",
        over: "第二份副本的保护与之前相同",
        hint: "它更换了位置、被关闭，或保留已删除备份的天数变少。较短的天数要等之前的天数过去后才生效。如果不是你本人操作，请在网页界面的设置中改回，并更改密码。",
    },
    less: Words {
        wrong: "一台电脑的备份保护比以前减弱了",
        over: "该电脑的备份保护与之前相同",
        hint: "某个任务保留的备份变少、包含的文件变少、运行频率大幅降低、所用程序被移除或更改，或被关闭，或者某台电脑的访问权限被取消。如果不是你本人操作，请在网页界面中改回，并更改密码。",
    },
    unlocked: Words {
        wrong: "一个用户被解锁，或不再需要验证码",
        over: "该用户已再次被锁定",
        hint: "有人以管理员身份解锁了该用户，或移除了其登录的第二步验证。如果不是你本人操作，请锁定该用户并更改密码。",
    },
    connected: Words {
        wrong: "有新电脑连接",
        over: "该电脑已被移除",
        hint: "它可以备份到此服务器并占满存储空间，但看不到其他电脑的备份。如果不是你本人操作，请在网页界面中删除它，并更改密码。",
    },
    trials_off: Words {
        wrong: "定期还原测试已关闭",
        over: "定期还原测试已重新开启",
        hint: "系统不再自动检查备份能否取回。如果不是你本人操作，请在网页界面的设置中重新开启，并更改密码。",
    },
    passkey_added: Words {
        wrong: "已添加通行密钥",
        over: "已添加通行密钥",
        hint: "从现在起，它无需密码即可登录。如果不是你本人，也不是此处列出的人操作，请更改密码：这会删除所有通行密钥。对于其他用户，请发送新的邀请。",
    },
    shared: Words {
        wrong: "已创建文件或文件夹的链接",
        over: "已创建文件或文件夹的链接",
        hint: "任何拥有链接的人都无需账户即可获取该文件或文件夹。如果不是你本人操作，请在设置的“已分享的链接”中终止链接，并更改密码。",
    },
    silenced: Words {
        wrong: "通知设置已更改",
        over: "通知设置保持不变",
        hint: "此渠道今后可能不再收到通知，或只收到其中一部分。如果不是你本人操作，请在网页界面的设置中检查通知和锁定期，并更改密码。",
    },
    paused: "这台电脑的备份已暂停。在网页界面或电脑上继续之前，不会有新的备份。",
    report: ReportWords {
        title: "每周备份报告",
        week: "最近 7 天的备份",
        good: "成功",
        gaps: "有缺失",
        failed: "失败",
        newest: "最新备份",
        never: "从未",
        overdue: "逾期",
        paused: "备份已暂停",
        stored: "已用空间",
        grown: "7 天内",
        checked: "上次检查存储",
        copied: "第二份副本完整",
        off: "未设置",
        comma: false,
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
                &texts.tried,
                &texts.untried,
                &texts.warned,
                &texts.quota,
                &texts.emptied,
                &texts.still,
                &texts.newer,
                &texts.drill,
                &texts.lowering,
                &texts.jumped,
                &texts.raised,
                &texts.code,
                &texts.used,
                &texts.guessed,
                &texts.joined,
                &texts.deleted,
                &texts.weakened,
                &texts.less,
                &texts.unlocked,
                &texts.silenced,
            ];
            for (index, words) in kinds.iter().enumerate() {
                assert_ne!(words.wrong, words.over, "{code}");
                assert_eq!(words.wrong.contains("{days}"), index == 2, "{code}");
                assert!(!words.over.contains('{') && !words.hint.contains('{'));
            }
            let own = [
                texts.device,
                texts.job,
                texts.member,
                texts.trial,
                texts.trial_text,
                texts.paused,
                texts.report.title,
                texts.report.week,
                texts.report.good,
                texts.report.gaps,
                texts.report.failed,
                texts.report.newest,
                texts.report.never,
                texts.report.overdue,
                texts.report.paused,
                texts.report.stored,
                texts.report.grown,
                texts.report.checked,
                texts.report.copied,
                texts.report.off,
            ];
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
