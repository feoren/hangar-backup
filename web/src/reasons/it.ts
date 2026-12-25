import type { Sentences } from "../reason";

export const it: Sentences = {
  silent:
    "Il computer non si è fatto sentire per dieci minuti, quindi il backup è stato chiuso. Controlla che sia acceso e collegato alla rete.",
  server_stopped: "Il server si è fermato a metà del backup. Avvia di nuovo il backup.",
  agent_stopped: "Il computer o il suo agente si è fermato a metà del backup. Ricomincia da solo.",
  hook_before_exit:
    "Lo script prima del backup è fallito, quindi non c'è alcun backup. Controllalo sul computer.",
  hook_after_exit:
    "Tutti i file sono salvati, ma lo script dopo il backup è fallito. Controllalo sul computer. Il computer riprova da solo.",
  drive_moved:
    "L'unità ora ha un'altra lettera, quindi da lì non è stato salvato nulla. Ridalle quella di prima o cambia le cartelle dell'attività.",
  drive_missing:
    "L'unità non è collegata, quindi da lì non è stato salvato nulla. Collegala e sarà inclusa nel prossimo backup.",
  cancelled: "Il backup è stato annullato.",
  server_unreachable:
    "Il computer non è riuscito a raggiungere il server. Controlla la rete e se il server è in funzione.",
  run_rejected: "Il server non ha accettato il backup terminato. Avvia di nuovo il backup.",
  agent_failed:
    "Qualcosa è andato storto nell'agente del computer. Riprova; se succede ancora, riavvia il computer.",
  pattern_unusable:
    "Uno dei modelli di ciò che viene escluso non è utilizzabile. Correggilo nell'attività.",
  all_empty:
    "Le cartelle scelte sono vuote, quindi non c'è un nuovo backup. Controlla prima se l'unità è collegata. Se mancano dei file, recuperali da un backup precedente.",
  nothing_readable:
    "Nessuna delle cartelle scelte si è potuta leggere per intero. Controlla se ci sono ancora e se si aprono.",
  image_unreadable:
    "Non è stato possibile leggere l'origine dell'immagine. Controlla se c'è ancora.",
  hook_before_failed:
    "Lo script prima del backup non è arrivato alla fine, quindi non c'è alcun backup. Controllalo sul computer.",
  hook_after_failed:
    "Tutti i file sono salvati, ma lo script dopo il backup non è arrivato alla fine. Controllalo sul computer. Il computer riprova da solo.",
  hooks_unusable:
    "La cartella degli script non è utilizzabile. Controlla sul computer chi può scriverci.",
  unknown_job: "Il computer non conosce ancora questa attività. Riprova tra un momento.",
  file_in_use: "Un altro programma sta usando il file. Chiudilo prima del prossimo backup.",
  file_unreadable: "Non è stato possibile leggerlo. Controlla i permessi sul computer.",
  file_gone: "È scomparso durante il backup.",
  file_changed: "Il file è cambiato durante la lettura. Nel backup c'è l'ultima versione letta.",
  file_too_large: "Il file è troppo grande per un backup.",
  file_in_cloud: "Il file è solo nel cloud. Tienilo anche sul computer se deve essere salvato.",
  folder_changed:
    "La cartella è cambiata o scomparsa durante la lettura. Controlla se l'unità è ancora collegata.",
  link_not_followed:
    "Lungo il percorso c'è un collegamento che altri possono modificare. Per sicurezza non è stato seguito.",
  name_unusable:
    "Un nome o la destinazione di un collegamento non si può salvare in un backup. Rinominalo sul computer.",
  name_reserved:
    "Questo nome è riservato ai ripristini e nulla di ciò che contiene viene salvato. Rinomina la cartella se è tua.",
  path_excluded:
    "È l'attività stessa a escluderlo. Cambia ciò che viene escluso o togli la cartella dall'attività.",
  path_is_link:
    "È solo un collegamento, quindi viene salvato solo quello. Scegli la cartella a cui porta.",
  path_empty: "Qui non c'è nulla da salvare.",
  other_platform:
    "Questi file vengono da un altro sistema e non possono andare in questo posto. Scegli una cartella in cui ripristinarli.",
  target_unusable: "La cartella non è valida su questo computer. Scegline un'altra.",
  restore_waits:
    "Un ripristino precedente aspetta ancora un file usato da un altro programma. Chiudi quel programma.",
  ended_early: "Il ripristino è finito prima che tornasse tutto. Avvialo di nuovo per il resto.",
  disk_full: "L'unità è piena. Libera spazio e riprova.",
  server_disk_full:
    "Il disco del server è pieno. Libera spazio lì, per esempio eliminando vecchi backup, ed esegui di nuovo il backup.",
  backup_damaged: "Questa parte del backup è danneggiata sul server. Prendila da un altro backup.",
  not_in_backup: "Questo non è nel backup. Guarda in uno precedente.",
  in_the_way: "In questo posto c'è già qualcos'altro. Spostalo o ripristina in un'altra cartella.",
  name_clash:
    "Due elementi del backup avrebbero qui lo stesso nome. Ripristinali in cartelle diverse.",
  too_deep:
    "Le cartelle sono annidate troppo in profondità per questo sistema. Ripristina in una cartella più in alto.",
  own_folder:
    "Questo posto appartiene al programma di backup e lì non si ripristina nulla. Scegli un'altra cartella.",
  write_failed: "Non è stato possibile scriverlo. Controlla i permessi e l'unità.",
  link_other_platform:
    "Questo collegamento viene da un altro sistema e qui non porta da nessuna parte.",
  attributes_not_set:
    "Il file è tornato, ma non è stato possibile impostare proprietario, data o attributi.",
  owner_not_kept:
    "I file sono tornati, ma hanno un proprietario diverso da prima. Controlla chi può aprirli.",
  special_left_out:
    "I file sono tornati, ma senza il permesso di essere eseguiti come il loro proprietario o gruppo. Impostalo di nuovo se serve a un programma.",
  made_above: "Mancava una cartella superiore ed è stata creata. Controlla chi può aprirla.",
  folder_open_to_all:
    "Chiunque possa accedere a questo computer può aprire la cartella. Controlla se va bene così.",
  folder_of_another: "La cartella appartiene a un altro utente. Controlla se va bene così.",
  trial_too_large: "I file sono troppi o troppo grandi per una prova.",
  trial_not_possible: "La prova non è stata possibile. Questo non dice nulla sul backup.",
  trial_unproven:
    "Nessuno dei file scelti è ancora sul computer com'è nel backup, perciò non c'era nulla da confrontare. Se succede spesso anche se hai cambiato ben poco, controlla i file sul computer: anche un ransomware li modifica.",
  trial_unanswered: "Il computer non ha risposto alla prova. Lascialo acceso per un po'.",
  no_space_for_trial:
    "Non c'è abbastanza spazio libero per una prova. Libera un po' di spazio sul computer.",
  came_back_different:
    "Il file è tornato diverso da com'è nel backup. Fai controllare i dati salvati nelle impostazioni.",
  image_target: "L'immagine non si può scrivere in questo posto. Scegline un altro.",
  image_differs:
    "Ciò che è stato scritto non è ciò che contiene il backup. Riscrivi l'immagine ancora una volta.",
  drive_removed:
    "L'unità è stata scollegata durante il backup, quindi non c'è alcun backup. Ricollegala e lasciala collegata fino alla fine.",
  path_missing:
    "Una cartella o un file dell'attività non c'è: l'unità non è collegata, oppure è stato eliminato o rinominato. Controlla l'attività.",
  hook_after_owed:
    "Lo script dopo un backup precedente non è ancora finito bene. Controllalo sul computer. Il computer riprova da solo.",
  paused:
    "Il computer è rimasto in pausa troppo a lungo, il backup non poteva aspettare tanto. Viene eseguito da solo dopo la pausa.",
  quota:
    "Il limite di spazio di questo computer è raggiunto, perciò non parte nessun nuovo backup. Alzalo nella pagina del computer o elimina vecchi backup.",
  quota_reached:
    "Il backup ha superato il limite di spazio di questo computer e perciò è stato interrotto. Alzalo nella pagina del computer o elimina vecchi backup.",
  stalled:
    "Il computer era raggiungibile, ma non ha inviato dati per ore, perciò il backup è stato interrotto. Se un nuovo tentativo non aiuta, riavvia il computer.",
  update_unsigned:
    "Non è dimostrato che la nuova versione venga dal produttore, perciò non è stata installata. Metti sul server i file originali di una versione pubblicata.",
  update_failed:
    "Non è stato possibile scaricare o installare la nuova versione. Il computer continua con quella vecchia. Riprova.",
  update_taken_back:
    "La nuova versione non è partita o non ha raggiunto il server, perciò è tornata quella vecchia. I backup continuano come prima.",
  "detail.said": "Messaggio: {detail}",
  "detail.code": "Codice di uscita: {detail}",
  "detail.drive": "Ora è: {detail}",
  "detail.count": "Interessati: {detail}",
  "detail.file": "File: {detail}",
  "detail.folder": "Cartella: {detail}",
  "detail.script": "Script: {detail}",

  // Whole disks
  disk_missing: "Il disco non c'è o non si distingue da un altro. Collegalo e riprova.",
  disk_in_use: "Il disco è in uso. Smontalo, chiudi i programmi che lo usano e riprova.",
  disk_system:
    "Il sistema gira da questo disco, quindi non è stato scritto. Può farlo solo la chiavetta di avvio.",
  disk_no_rights:
    "Il programma sul computer non può accedere al disco. Installalo di nuovo lì come servizio.",
  disk_locked: "Un'unità del disco è bloccata con BitLocker. Sbloccala e riprova.",
  disk_partition_table: "La tabella delle partizioni del disco è danneggiata e non è leggibile.",
  disk_unsupported: "Questo tipo di disco non è supportato.",
  disk_too_small:
    "Il disco è più piccolo di quello del backup. Usane uno almeno altrettanto grande.",
  disk_sector:
    "Il disco è fatto diversamente da quello del backup, i suoi settori hanno un'altra dimensione. Usane un altro. Succede anche se il backup non indica la dimensione dei settori.",
  disk_changed:
    "Nel frattempo il disco è stato modificato o usato. Chiudi i programmi che lo usano e riprova.",
  disk_replaced:
    "Il disco ha una tabella delle partizioni diversa da prima. Controlla che sia quello giusto.",
  disk_volume_live:
    "Questa unità è stata letta mentre era in uso. I file aperti in quel momento possono essere incompleti.",
  "detail.volume": "Unità: {detail}",
};
