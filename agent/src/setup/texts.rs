//! What the installer says in its window, in the 12 languages of the Hangar family. German uses "du".
//! `{address}` and the like stand for a value, see [`fill`].

pub struct Texts {
    /// What counts as a yes, besides the English one; the question names the first.
    pub yes: &'static [&'static str],
    pub no_invite: &'static str,
    pub download_again: &'static str,
    pub double_click_again: &'static str,
    pub connect_again: &'static str,
    pub press_enter: &'static str,
    pub elevating: &'static str,
    pub failed_code: &'static str,
    pub connects_to: &'static str,
    pub fingerprint: &'static str,
    pub question: &'static str,
    pub cancelled: &'static str,
    pub connected: &'static str,
    pub installed: &'static str,
    pub failed: &'static str,
    pub refused: &'static str,
    pub bad_invite: &'static str,
    pub unreachable: &'static str,
    pub declined: &'static str,
    pub not_running: &'static str,
    pub removed: &'static str,
}

/// In the display language of whoever double-clicks, as the icon beside the clock chooses it.
#[cfg(windows)]
pub fn own() -> &'static Texts {
    of(&sys_locale::get_locale().unwrap_or_default())
}

pub fn of(tag: &str) -> &'static Texts {
    let language = tag.split(['-', '_', '\0']).next().unwrap_or_default();
    let found = ALL.iter().find(|(code, _)| *code == language);
    found.map_or(&ENGLISH, |(_, texts)| texts)
}

/// Puts `value` where `{name}` stands.
pub fn fill(text: &str, name: &str, value: &str) -> String {
    text.replace(&format!("{{{name}}}"), value)
}

const ENGLISH: Texts = Texts {
    yes: &["y", "yes"],
    no_invite: "This installer holds no invite.",
    download_again: "Download a new installer in the web interface.",
    double_click_again: "Double-click the file again and allow the administrator rights.",
    connect_again: "Double-click the installer again and answer R to connect the computer anew.",
    press_enter: "Press Enter to close",
    elevating: "The installation goes on in a new window. Allow the administrator rights if Windows asks.",
    failed_code: "The installation failed (exit code {code}). The other window said why.",
    connects_to: "This installer connects this computer to {address}",
    fingerprint: "Certificate fingerprint of the server: {fingerprint}",
    question: "Continue? [y/N] ",
    cancelled: "Cancelled, nothing was installed.",
    connected: "This computer is already connected to {address}. Type R and Enter to connect it again as a new computer, or only Enter to keep the connection and just install. ",
    installed: "Installed as {path}. The agent runs now and starts with the computer.",
    failed: "The installation failed:",
    refused: "The server refused the invite: it is wrong, used already or older than an hour.",
    bad_invite: "The invite in this installer is damaged.",
    unreachable: "The server cannot be reached. Check that it runs and that this computer is in the same network.",
    declined: "Windows did not grant the administrator rights.",
    not_running: "The service did not start. The reason is in {log}",
    removed: "Installed, but the server no longer knows this computer, so nothing is backed up.",
};

static ALL: [(&str, Texts); 12] = [
    ("en", ENGLISH),
    ("de", Texts {
        yes: &["j", "ja"],
        no_invite: "In diesem Installationsprogramm steckt keine Einladung.",
        download_again: "Lade in der Weboberfläche ein neues Installationsprogramm herunter.",
        double_click_again: "Doppelklicke die Datei noch einmal und erlaube die Administratorrechte.",
        connect_again: "Doppelklicke das Installationsprogramm noch einmal und antworte mit R, um den Computer neu zu verbinden.",
        press_enter: "Zum Schließen Enter drücken",
        elevating: "Die Installation geht in einem neuen Fenster weiter. Erlaube die Administratorrechte, wenn Windows danach fragt.",
        failed_code: "Die Installation ist fehlgeschlagen (Code {code}). Der Grund stand im anderen Fenster.",
        connects_to: "Dieses Installationsprogramm verbindet diesen Computer mit {address}",
        fingerprint: "Fingerabdruck des Server-Zertifikats: {fingerprint}",
        question: "Fortfahren? [j/N] ",
        cancelled: "Abgebrochen, es wurde nichts installiert.",
        connected: "Dieser Computer ist schon mit {address} verbunden. Tippe R und Enter, um ihn als neuen Computer zu verbinden, oder nur Enter, um die Verbindung zu behalten und nur zu installieren. ",
        installed: "Installiert als {path}. Der Agent läuft jetzt und startet mit dem Computer.",
        failed: "Die Installation ist fehlgeschlagen:",
        refused: "Der Server hat die Einladung abgelehnt: Sie ist falsch, schon benutzt oder älter als eine Stunde.",
        bad_invite: "Die Einladung in diesem Installationsprogramm ist beschädigt.",
        unreachable: "Der Server ist nicht erreichbar. Prüfe, ob er läuft und ob dieser Computer im selben Netzwerk ist.",
        declined: "Windows hat die Administratorrechte nicht erteilt.",
        not_running: "Der Dienst ist nicht gestartet. Der Grund steht in {log}",
        removed: "Installiert, aber der Server kennt diesen Computer nicht mehr, es wird also nichts gesichert.",
    }),
    ("el", Texts {
        yes: &["ν", "ναι", "nai"],
        no_invite: "Αυτό το πρόγραμμα εγκατάστασης δεν περιέχει πρόσκληση.",
        download_again: "Κατέβασε νέο πρόγραμμα εγκατάστασης από το περιβάλλον ιστού.",
        double_click_again: "Κάνε πάλι διπλό κλικ στο αρχείο και επίτρεψε τα δικαιώματα διαχειριστή.",
        connect_again: "Κάνε πάλι διπλό κλικ στο πρόγραμμα εγκατάστασης και απάντησε R για να συνδέσεις ξανά τον υπολογιστή.",
        press_enter: "Πάτησε Enter για κλείσιμο",
        elevating: "Η εγκατάσταση συνεχίζεται σε νέο παράθυρο. Επίτρεψε τα δικαιώματα διαχειριστή, αν τα ζητήσουν τα Windows.",
        failed_code: "Η εγκατάσταση απέτυχε (κωδικός {code}). Ο λόγος εμφανίστηκε στο άλλο παράθυρο.",
        connects_to: "Αυτό το πρόγραμμα εγκατάστασης συνδέει τον υπολογιστή με το {address}",
        fingerprint: "Αποτύπωμα του πιστοποιητικού του διακομιστή: {fingerprint}",
        question: "Συνέχεια; [ν/Ο] ",
        cancelled: "Ακυρώθηκε, δεν εγκαταστάθηκε τίποτα.",
        connected: "Αυτός ο υπολογιστής είναι ήδη συνδεδεμένος με το {address}. Πληκτρολόγησε R και Enter για να συνδεθεί ξανά ως νέος υπολογιστής ή μόνο Enter για να κρατήσεις τη σύνδεση και να γίνει μόνο η εγκατάσταση. ",
        installed: "Εγκαταστάθηκε ως {path}. Ο πράκτορας εκτελείται τώρα και ξεκινά μαζί με τον υπολογιστή.",
        failed: "Η εγκατάσταση απέτυχε:",
        refused: "Ο διακομιστής απέρριψε την πρόσκληση: είναι λανθασμένη, έχει ήδη χρησιμοποιηθεί ή είναι παλαιότερη από μία ώρα.",
        bad_invite: "Η πρόσκληση σε αυτό το πρόγραμμα εγκατάστασης είναι κατεστραμμένη.",
        unreachable: "Δεν είναι δυνατή η σύνδεση με τον διακομιστή. Έλεγξε ότι λειτουργεί και ότι ο υπολογιστής είναι στο ίδιο δίκτυο.",
        declined: "Τα Windows δεν έδωσαν τα δικαιώματα διαχειριστή.",
        not_running: "Η υπηρεσία δεν ξεκίνησε. Ο λόγος βρίσκεται στο {log}",
        removed: "Εγκαταστάθηκε, αλλά ο διακομιστής δεν γνωρίζει πια αυτόν τον υπολογιστή, οπότε δεν δημιουργούνται αντίγραφα.",
    }),
    ("es", Texts {
        yes: &["s", "sí", "si"],
        no_invite: "Este instalador no contiene ninguna invitación.",
        download_again: "Descarga un instalador nuevo en la interfaz web.",
        double_click_again: "Haz otra vez doble clic en el archivo y permite los derechos de administrador.",
        connect_again: "Haz otra vez doble clic en el instalador y responde R para conectar el equipo de nuevo.",
        press_enter: "Pulsa Enter para cerrar",
        elevating: "La instalación sigue en una ventana nueva. Permite los derechos de administrador si Windows los pide.",
        failed_code: "La instalación ha fallado (código {code}). El motivo aparecía en la otra ventana.",
        connects_to: "Este instalador conecta este equipo con {address}",
        fingerprint: "Huella del certificado del servidor: {fingerprint}",
        question: "¿Continuar? [s/N] ",
        cancelled: "Cancelado, no se ha instalado nada.",
        connected: "Este equipo ya está conectado con {address}. Escribe R y Enter para conectarlo otra vez como equipo nuevo, o solo Enter para conservar la conexión y únicamente instalar. ",
        installed: "Instalado como {path}. El agente ya está en marcha y se inicia con el equipo.",
        failed: "La instalación ha fallado:",
        refused: "El servidor ha rechazado la invitación: es incorrecta, ya se ha usado o tiene más de una hora.",
        bad_invite: "La invitación de este instalador está dañada.",
        unreachable: "No se puede acceder al servidor. Comprueba que esté en marcha y que este equipo esté en la misma red.",
        declined: "Windows no ha concedido los derechos de administrador.",
        not_running: "El servicio no se ha iniciado. El motivo está en {log}",
        removed: "Instalado, pero el servidor ya no conoce este equipo, así que no se copia nada.",
    }),
    ("fr", Texts {
        yes: &["o", "oui"],
        no_invite: "Ce programme d’installation ne contient pas d’invitation.",
        download_again: "Télécharge un nouveau programme d’installation dans l’interface web.",
        double_click_again: "Double-clique à nouveau sur le fichier et autorise les droits d’administrateur.",
        connect_again: "Double-clique à nouveau sur le programme d’installation et réponds R pour reconnecter l’ordinateur.",
        press_enter: "Appuie sur Entrée pour fermer",
        elevating: "L’installation continue dans une nouvelle fenêtre. Autorise les droits d’administrateur si Windows les demande.",
        failed_code: "L’installation a échoué (code {code}). La raison était dans l’autre fenêtre.",
        connects_to: "Ce programme d’installation connecte cet ordinateur à {address}",
        fingerprint: "Empreinte du certificat du serveur : {fingerprint}",
        question: "Continuer ? [o/N] ",
        cancelled: "Annulé, rien n’a été installé.",
        connected: "Cet ordinateur est déjà connecté à {address}. Tape R puis Entrée pour le connecter à nouveau comme nouvel ordinateur, ou seulement Entrée pour garder la connexion et juste installer. ",
        installed: "Installé sous {path}. L’agent fonctionne maintenant et démarre avec l’ordinateur.",
        failed: "L’installation a échoué :",
        refused: "Le serveur a refusé l’invitation : elle est fausse, déjà utilisée ou date de plus d’une heure.",
        bad_invite: "L’invitation de ce programme d’installation est endommagée.",
        unreachable: "Le serveur est injoignable. Vérifie qu’il fonctionne et que cet ordinateur est sur le même réseau.",
        declined: "Windows n’a pas accordé les droits d’administrateur.",
        not_running: "Le service n’a pas démarré. La raison se trouve dans {log}",
        removed: "Installé, mais le serveur ne connaît plus cet ordinateur : rien n’est donc sauvegardé.",
    }),
    ("it", Texts {
        yes: &["s", "sì", "si"],
        no_invite: "Questo programma di installazione non contiene un invito.",
        download_again: "Scarica un nuovo programma di installazione dall’interfaccia web.",
        double_click_again: "Fai di nuovo doppio clic sul file e consenti i diritti di amministratore.",
        connect_again: "Fai di nuovo doppio clic sul programma di installazione e rispondi R per ricollegare il computer.",
        press_enter: "Premi Invio per chiudere",
        elevating: "L’installazione continua in una nuova finestra. Consenti i diritti di amministratore se Windows li chiede.",
        failed_code: "L’installazione non è riuscita (codice {code}). Il motivo era nell’altra finestra.",
        connects_to: "Questo programma di installazione collega questo computer a {address}",
        fingerprint: "Impronta del certificato del server: {fingerprint}",
        question: "Continuare? [s/N] ",
        cancelled: "Annullato, non è stato installato nulla.",
        connected: "Questo computer è già collegato a {address}. Digita R e Invio per collegarlo di nuovo come nuovo computer, oppure solo Invio per mantenere il collegamento e soltanto installare. ",
        installed: "Installato come {path}. L’agente è in funzione e si avvia con il computer.",
        failed: "L’installazione non è riuscita:",
        refused: "Il server ha rifiutato l’invito: è sbagliato, già usato o più vecchio di un’ora.",
        bad_invite: "L’invito in questo programma di installazione è danneggiato.",
        unreachable: "Il server non è raggiungibile. Controlla che sia in funzione e che questo computer sia nella stessa rete.",
        declined: "Windows non ha concesso i diritti di amministratore.",
        not_running: "Il servizio non si è avviato. Il motivo è in {log}",
        removed: "Installato, ma il server non conosce più questo computer, quindi non viene salvato nulla.",
    }),
    ("ja", Texts {
        yes: &["y", "はい"],
        no_invite: "このインストーラーには招待が含まれていません。",
        download_again: "ウェブ画面で新しいインストーラーをダウンロードしてください。",
        double_click_again: "ファイルをもう一度ダブルクリックし、管理者権限を許可してください。",
        connect_again: "インストーラーをもう一度ダブルクリックし、R と答えてコンピューターを接続し直してください。",
        press_enter: "Enter キーを押すと閉じます",
        elevating: "インストールは新しいウィンドウで続きます。Windows に確認されたら、管理者権限を許可してください。",
        failed_code: "インストールに失敗しました (コード {code})。理由はもう一方のウィンドウに表示されていました。",
        connects_to: "このインストーラーは、このコンピューターを次のサーバーに接続します: {address}",
        fingerprint: "サーバー証明書のフィンガープリント: {fingerprint}",
        question: "続けますか? [y/N] ",
        cancelled: "キャンセルしました。何もインストールされていません。",
        connected: "このコンピューターはすでに {address} に接続されています。新しいコンピューターとして接続し直すには R と Enter を、接続をそのままにしてインストールだけ行うには Enter だけを押してください。 ",
        installed: "{path} としてインストールしました。エージェントは動作中で、コンピューターとともに起動します。",
        failed: "インストールに失敗しました:",
        refused: "サーバーが招待を拒否しました。招待が間違っているか、使用済みか、1 時間以上前のものです。",
        bad_invite: "このインストーラーの招待は壊れています。",
        unreachable: "サーバーに接続できません。サーバーが動作していること、このコンピューターが同じネットワークにあることを確認してください。",
        declined: "Windows で管理者権限が許可されませんでした。",
        not_running: "サービスが起動しませんでした。理由はこちらにあります: {log}",
        removed: "インストールしましたが、サーバーにこのコンピューターの登録がないため、何もバックアップされません。",
    }),
    ("pl", Texts {
        yes: &["t", "tak"],
        no_invite: "Ten instalator nie zawiera zaproszenia.",
        download_again: "Pobierz nowy instalator w interfejsie webowym.",
        double_click_again: "Kliknij plik dwukrotnie jeszcze raz i zezwól na uprawnienia administratora.",
        connect_again: "Kliknij instalator dwukrotnie jeszcze raz i odpowiedz R, aby połączyć komputer na nowo.",
        press_enter: "Naciśnij Enter, aby zamknąć",
        elevating: "Instalacja trwa dalej w nowym oknie. Zezwól na uprawnienia administratora, jeśli Windows o to zapyta.",
        failed_code: "Instalacja nie powiodła się (kod {code}). Przyczyna była podana w drugim oknie.",
        connects_to: "Ten instalator łączy ten komputer z {address}",
        fingerprint: "Odcisk certyfikatu serwera: {fingerprint}",
        question: "Kontynuować? [t/N] ",
        cancelled: "Anulowano, nic nie zostało zainstalowane.",
        connected: "Ten komputer jest już połączony z {address}. Wpisz R i naciśnij Enter, aby połączyć go ponownie jako nowy komputer, albo naciśnij tylko Enter, aby zachować połączenie i jedynie zainstalować. ",
        installed: "Zainstalowano jako {path}. Agent już działa i uruchamia się razem z komputerem.",
        failed: "Instalacja nie powiodła się:",
        refused: "Serwer odrzucił zaproszenie: jest błędne, już użyte albo starsze niż godzina.",
        bad_invite: "Zaproszenie w tym instalatorze jest uszkodzone.",
        unreachable: "Nie można połączyć się z serwerem. Sprawdź, czy działa i czy ten komputer jest w tej samej sieci.",
        declined: "Windows nie przyznał uprawnień administratora.",
        not_running: "Usługa się nie uruchomiła. Przyczyna jest w {log}",
        removed: "Zainstalowano, ale serwer nie zna już tego komputera, więc nic nie jest zapisywane w kopii.",
    }),
    ("pt", Texts {
        yes: &["s", "sim"],
        no_invite: "Este instalador não contém nenhum convite.",
        download_again: "Descarrega um novo instalador na interface web.",
        double_click_again: "Faz de novo duplo clique no ficheiro e permite os direitos de administrador.",
        connect_again: "Faz de novo duplo clique no instalador e responde R para voltar a ligar o computador.",
        press_enter: "Prime Enter para fechar",
        elevating: "A instalação continua numa nova janela. Permite os direitos de administrador se o Windows os pedir.",
        failed_code: "A instalação falhou (código {code}). O motivo estava na outra janela.",
        connects_to: "Este instalador liga este computador a {address}",
        fingerprint: "Impressão digital do certificado do servidor: {fingerprint}",
        question: "Continuar? [s/N] ",
        cancelled: "Cancelado, nada foi instalado.",
        connected: "Este computador já está ligado a {address}. Escreve R e Enter para o ligar de novo como novo computador, ou só Enter para manter a ligação e apenas instalar. ",
        installed: "Instalado como {path}. O agente já está a funcionar e arranca com o computador.",
        failed: "A instalação falhou:",
        refused: "O servidor recusou o convite: está errado, já foi usado ou tem mais de uma hora.",
        bad_invite: "O convite neste instalador está danificado.",
        unreachable: "Não é possível contactar o servidor. Verifica se está a funcionar e se este computador está na mesma rede.",
        declined: "O Windows não concedeu os direitos de administrador.",
        not_running: "O serviço não arrancou. O motivo está em {log}",
        removed: "Instalado, mas o servidor já não conhece este computador, por isso nada é copiado.",
    }),
    ("ru", Texts {
        yes: &["д", "да"],
        no_invite: "В этом установщике нет приглашения.",
        download_again: "Скачай новый установщик в веб-интерфейсе.",
        double_click_again: "Щёлкни файл дважды ещё раз и разреши права администратора.",
        connect_again: "Щёлкни установщик дважды ещё раз и ответь R, чтобы подключить компьютер заново.",
        press_enter: "Нажми Enter, чтобы закрыть",
        elevating: "Установка продолжится в новом окне. Разреши права администратора, если Windows спросит.",
        failed_code: "Установка не удалась (код {code}). Причина была указана в другом окне.",
        connects_to: "Этот установщик подключает компьютер к {address}",
        fingerprint: "Отпечаток сертификата сервера: {fingerprint}",
        question: "Продолжить? [д/Н] ",
        cancelled: "Отменено, ничего не установлено.",
        connected: "Этот компьютер уже подключён к {address}. Введи R и нажми Enter, чтобы подключить его заново как новый компьютер, или нажми только Enter, чтобы сохранить подключение и просто установить программу. ",
        installed: "Установлено как {path}. Агент уже работает и запускается вместе с компьютером.",
        failed: "Установка не удалась:",
        refused: "Сервер отклонил приглашение: оно неверное, уже использовано или старше часа.",
        bad_invite: "Приглашение в этом установщике повреждено.",
        unreachable: "Сервер недоступен. Проверь, что он работает и что этот компьютер в той же сети.",
        declined: "Windows не предоставила права администратора.",
        not_running: "Служба не запустилась. Причина указана в {log}",
        removed: "Установлено, но сервер больше не знает этот компьютер, поэтому ничего не сохраняется.",
    }),
    ("tr", Texts {
        yes: &["e", "evet"],
        no_invite: "Bu yükleyicide davet yok.",
        download_again: "Web arayüzünden yeni bir yükleyici indir.",
        double_click_again: "Dosyaya yeniden çift tıkla ve yönetici haklarına izin ver.",
        connect_again: "Yükleyiciye yeniden çift tıkla ve bilgisayarı baştan bağlamak için R yanıtını ver.",
        press_enter: "Kapatmak için Enter’a bas",
        elevating: "Kurulum yeni bir pencerede sürüyor. Windows sorarsa yönetici haklarına izin ver.",
        failed_code: "Kurulum başarısız oldu (kod {code}). Nedeni öteki pencerede yazıyordu.",
        connects_to: "Bu yükleyici bu bilgisayarı şuraya bağlar: {address}",
        fingerprint: "Sunucu sertifikasının parmak izi: {fingerprint}",
        question: "Devam edilsin mi? [e/H] ",
        cancelled: "İptal edildi, hiçbir şey kurulmadı.",
        connected: "Bu bilgisayar zaten şuraya bağlı: {address}. Yeni bir bilgisayar olarak yeniden bağlamak için R yazıp Enter’a bas, bağlantıyı koruyup yalnızca kurmak için sadece Enter’a bas. ",
        installed: "Şu dosya olarak kuruldu: {path}. Aracı şimdi çalışıyor ve bilgisayarla birlikte başlıyor.",
        failed: "Kurulum başarısız oldu:",
        refused: "Sunucu daveti reddetti: yanlış, daha önce kullanılmış ya da bir saatten eski.",
        bad_invite: "Bu yükleyicideki davet bozuk.",
        unreachable: "Sunucuya ulaşılamıyor. Çalıştığını ve bu bilgisayarın aynı ağda olduğunu denetle.",
        declined: "Windows yönetici haklarını vermedi.",
        not_running: "Hizmet başlamadı. Nedeni şurada: {log}",
        removed: "Kuruldu, ama sunucu bu bilgisayarı artık tanımıyor, bu yüzden hiçbir şey yedeklenmiyor.",
    }),
    ("zh", Texts {
        yes: &["y", "是"],
        no_invite: "此安装程序不含邀请。",
        download_again: "请在网页界面下载新的安装程序。",
        double_click_again: "请再次双击该文件，并允许管理员权限。",
        connect_again: "请再次双击安装程序并回答 R，以重新连接电脑。",
        press_enter: "按 Enter 键关闭",
        elevating: "安装将在新窗口中继续。如果 Windows 询问，请允许管理员权限。",
        failed_code: "安装失败（代码 {code}）。原因显示在另一个窗口中。",
        connects_to: "此安装程序会将这台电脑连接到 {address}",
        fingerprint: "服务器证书指纹：{fingerprint}",
        question: "是否继续？[y/N] ",
        cancelled: "已取消，未安装任何内容。",
        connected: "这台电脑已连接到 {address}。输入 R 并按 Enter，可作为新电脑重新连接；只按 Enter 则保留现有连接，仅进行安装。 ",
        installed: "已安装为 {path}。代理正在运行，并会随电脑启动。",
        failed: "安装失败：",
        refused: "服务器拒绝了邀请：邀请有误、已被使用或已超过一小时。",
        bad_invite: "此安装程序中的邀请已损坏。",
        unreachable: "无法连接服务器。请检查服务器是否在运行，以及这台电脑是否在同一网络中。",
        declined: "Windows 未授予管理员权限。",
        not_running: "服务未启动。原因见 {log}",
        removed: "已安装，但服务器已不认识这台电脑，因此不会备份任何内容。",
    }),
];

#[cfg(test)]
mod tests {
    use super::*;

    impl Texts {
        fn all(&self) -> [&'static str; 20] {
            [
                self.no_invite,
                self.download_again,
                self.double_click_again,
                self.connect_again,
                self.press_enter,
                self.elevating,
                self.failed_code,
                self.connects_to,
                self.fingerprint,
                self.question,
                self.cancelled,
                self.connected,
                self.installed,
                self.failed,
                self.refused,
                self.bad_invite,
                self.unreachable,
                self.declined,
                self.not_running,
                self.removed,
            ]
        }
    }

    fn places(text: &str) -> Vec<&str> {
        let parts = text.split('{').skip(1);
        parts
            .filter_map(|part| part.split_once('}'))
            .map(|(name, _)| name)
            .collect()
    }

    #[test]
    fn every_language_has_every_text_with_its_places() {
        for (language, texts) in &ALL {
            for (text, english) in texts.all().iter().zip(ENGLISH.all()) {
                assert!(!text.trim().is_empty(), "{language}: {english}");
                assert_eq!(places(text), places(english), "{language}: {text}");
                assert!(
                    !text.contains(['\u{2013}', '\u{2014}']),
                    "{language}: {text}"
                );
            }
            let named = format!("[{}/", texts.yes[0]);
            assert!(texts.question.contains(&named), "{language}");
        }
    }

    #[test]
    fn the_language_follows_the_system() {
        assert_eq!(of("de-AT").yes[0], "j");
        assert_eq!(of("pt_BR").cancelled, of("pt").cancelled);
        assert_eq!(of("zh-Hans-CN").yes[1], "是");
        for unknown in ["", "nl-NL", "deu"] {
            assert_eq!(of(unknown).cancelled, ENGLISH.cancelled, "{unknown:?}");
        }
    }

    #[test]
    fn a_value_takes_its_place() {
        let text = fill(of("de").connects_to, "address", "https://backup:8480");
        assert!(text.ends_with(" mit https://backup:8480"), "{text}");
    }
}
