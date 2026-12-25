import type { Sentences } from "../reason";

export const de: Sentences = {
  silent:
    "Der Computer hat sich zehn Minuten nicht gemeldet, deshalb wurde das Backup beendet. Prüfe, ob er an und im Netzwerk ist.",
  server_stopped: "Der Server wurde mitten im Backup beendet. Starte das Backup noch einmal.",
  agent_stopped:
    "Der Computer oder sein Agent wurde mitten im Backup beendet. Es beginnt von selbst noch einmal.",
  hook_before_exit:
    "Das Skript vor dem Backup ist gescheitert, deshalb gibt es kein Backup. Sieh es dir auf dem Computer an.",
  hook_after_exit:
    "Alle Dateien sind gesichert, aber das Skript nach dem Backup ist gescheitert. Sieh es dir auf dem Computer an. Der Computer versucht es von selbst wieder.",
  drive_moved:
    "Das Laufwerk hat jetzt einen anderen Buchstaben, deshalb wurde von dort nichts gesichert. Gib ihm den alten zurück oder ändere die Ordner des Auftrags.",
  drive_missing:
    "Das Laufwerk ist nicht angesteckt, deshalb wurde von dort nichts gesichert. Stecke es an, dann ist es beim nächsten Backup dabei.",
  cancelled: "Das Backup wurde abgebrochen.",
  server_unreachable:
    "Der Computer konnte den Server nicht erreichen. Prüfe das Netzwerk und ob der Server läuft.",
  run_rejected:
    "Der Server hat das fertige Backup nicht angenommen. Starte das Backup noch einmal.",
  agent_failed:
    "Im Agenten auf dem Computer ist etwas schiefgegangen. Versuche es noch einmal; passiert es wieder, starte den Computer neu.",
  pattern_unusable:
    "Eines der Muster für das, was ausgelassen wird, ist nicht brauchbar. Korrigiere es im Auftrag.",
  all_empty:
    "In den gewählten Ordnern liegt nichts, deshalb gibt es kein neues Backup. Prüfe zuerst, ob das Laufwerk verbunden ist. Fehlen Dateien, hol sie aus einem früheren Backup zurück.",
  nothing_readable:
    "Keiner der gewählten Ordner ließ sich vollständig lesen. Prüfe, ob es sie noch gibt und ob sie sich öffnen lassen.",
  image_unreadable:
    "Das, woraus das Abbild entsteht, ließ sich nicht lesen. Prüfe, ob es noch da ist.",
  hook_before_failed:
    "Das Skript vor dem Backup lief nicht bis zum Ende, deshalb gibt es kein Backup. Sieh es dir auf dem Computer an.",
  hook_after_failed:
    "Alle Dateien sind gesichert, aber das Skript nach dem Backup lief nicht bis zum Ende. Sieh es dir auf dem Computer an. Der Computer versucht es von selbst wieder.",
  hooks_unusable:
    "Der Ordner mit den Skripten ist nicht brauchbar. Prüfe auf dem Computer, wer darin schreiben darf.",
  unknown_job: "Der Computer kennt diesen Auftrag noch nicht. Versuche es gleich noch einmal.",
  file_in_use: "Ein anderes Programm benutzt die Datei. Schließe es vor dem nächsten Backup.",
  file_unreadable: "Das ließ sich nicht lesen. Prüfe die Rechte auf dem Computer.",
  file_gone: "Das ist während des Backups verschwunden.",
  file_changed: "Die Datei hat sich beim Lesen geändert. Im Backup ist der zuletzt gelesene Stand.",
  file_too_large: "Die Datei ist zu groß für ein Backup.",
  file_in_cloud:
    "Die Datei liegt nur in der Cloud. Behalte sie auch auf dem Computer, wenn sie gesichert werden soll.",
  folder_changed:
    "Der Ordner hat sich beim Lesen geändert oder ist verschwunden. Prüfe, ob das Laufwerk noch angesteckt ist.",
  link_not_followed:
    "Auf dem Weg dorthin liegt eine Verknüpfung, die andere ändern können. Sicherheitshalber ging es dort nicht weiter.",
  name_unusable:
    "Ein Name oder das Ziel einer Verknüpfung lässt sich nicht im Backup speichern. Benenne es auf dem Computer um.",
  name_reserved:
    "Dieser Name ist für Wiederherstellungen reserviert, darin wird nichts gesichert. Benenne den Ordner um, wenn er dir gehört.",
  path_excluded:
    "Der Auftrag lässt das selbst aus. Ändere, was ausgelassen wird, oder nimm den Ordner aus dem Auftrag.",
  path_is_link:
    "Das ist nur eine Verknüpfung, deshalb wird nur sie gesichert. Wähle den Ordner, zu dem sie führt.",
  path_empty: "Hier gibt es nichts zu sichern.",
  other_platform:
    "Diese Dateien kommen von einem anderen System und können nicht an diesen Ort. Wähle einen Ordner, in den sie zurückkommen.",
  target_unusable: "Der Ordner ist auf diesem Computer nicht gültig. Wähle einen anderen.",
  restore_waits:
    "Eine frühere Wiederherstellung wartet noch auf eine Datei, die ein anderes Programm benutzt. Schließe dieses Programm.",
  ended_early:
    "Die Wiederherstellung endete, bevor alles zurück war. Starte sie für den Rest noch einmal.",
  disk_full: "Das Laufwerk ist voll. Schaffe Platz und versuche es noch einmal.",
  server_disk_full:
    "Die Festplatte des Servers ist voll. Schaffe dort Platz, zum Beispiel durch Löschen alter Backups, und sichere noch einmal.",
  backup_damaged:
    "Dieser Teil des Backups ist auf dem Server beschädigt. Nimm ihn aus einem anderen Backup.",
  not_in_backup: "Das ist nicht im Backup. Sieh in einem früheren nach.",
  in_the_way:
    "An diesem Ort liegt schon etwas anderes. Verschiebe es oder stelle in einen anderen Ordner wieder her.",
  name_clash:
    "Zwei Dinge aus dem Backup hätten hier denselben Namen. Stelle sie in verschiedene Ordner wieder her.",
  too_deep:
    "Die Ordner sind für dieses System zu tief verschachtelt. Stelle in einen Ordner weiter oben wieder her.",
  own_folder:
    "Dieser Ort gehört dem Backup-Programm, dorthin kommt nichts zurück. Wähle einen anderen Ordner.",
  write_failed: "Das ließ sich nicht schreiben. Prüfe die Rechte und das Laufwerk.",
  link_other_platform: "Diese Verknüpfung kommt von einem anderen System und führt hier ins Leere.",
  attributes_not_set:
    "Die Datei ist zurück, aber Besitzer, Zeit oder Eigenschaften ließen sich nicht setzen.",
  owner_not_kept:
    "Die Dateien sind zurück, gehören aber jemand anderem als vorher. Prüfe, wer sie öffnen darf.",
  special_left_out:
    "Die Dateien sind zurück, aber ohne das Recht, als ihr Besitzer oder ihre Gruppe zu laufen. Setze es neu, wenn ein Programm es braucht.",
  made_above: "Ein Ordner darüber fehlte und wurde angelegt. Prüfe, wer ihn öffnen darf.",
  folder_open_to_all:
    "Alle, die sich an diesem Computer anmelden können, dürfen den Ordner öffnen. Prüfe, ob das in Ordnung ist.",
  folder_of_another: "Der Ordner gehört einem anderen Benutzer. Prüfe, ob das in Ordnung ist.",
  trial_too_large: "Die Dateien sind zu viele oder zu groß für eine Probe.",
  trial_not_possible: "Die Probe war nicht möglich. Über das Backup sagt das nichts.",
  trial_unproven:
    "Keine der ausgesuchten Dateien ist auf dem Computer noch so wie im Backup, deshalb gab es nichts zu vergleichen. Kommt das öfter vor, obwohl du kaum etwas geändert hast, sieh dir die Dateien auf dem Computer an: Auch Erpressersoftware verändert sie.",
  trial_unanswered:
    "Der Computer hat auf die Probe nicht geantwortet. Lass ihn eine Weile eingeschaltet.",
  no_space_for_trial:
    "Für eine Probe ist nicht genug Platz frei. Schaffe auf dem Computer etwas Platz.",
  came_back_different:
    "Die Datei kam anders zurück, als sie im Backup ist. Lass in den Einstellungen die gespeicherten Daten prüfen.",
  image_target: "Das Abbild lässt sich nicht an diesen Ort schreiben. Wähle einen anderen.",
  image_differs:
    "Geschrieben wurde etwas anderes, als im Backup ist. Schreibe das Abbild noch einmal zurück.",
  drive_removed:
    "Das Laufwerk wurde während des Backups abgezogen, deshalb gibt es kein Backup. Stecke es wieder an und lass es bis zum Ende dran.",
  path_missing:
    "Ein Ordner oder eine Datei des Auftrags ist nicht da: Das Laufwerk ist nicht angesteckt, oder etwas wurde gelöscht oder umbenannt. Sieh dir den Auftrag an.",
  hook_after_owed:
    "Das Skript nach einem früheren Backup ist noch nicht gut ausgegangen. Sieh es dir auf dem Computer an. Der Computer versucht es von selbst wieder.",
  paused:
    "Der Computer war zu lange pausiert, das Backup konnte nicht so lange warten. Nach der Pause wird es von selbst gemacht.",
  quota:
    "Die Speichergrenze dieses Computers ist erreicht, deshalb beginnt kein neues Backup. Erhöhe sie auf der Seite des Computers oder lösche alte Backups.",
  quota_reached:
    "Das Backup ging über die Speichergrenze dieses Computers hinaus und wurde deshalb beendet. Erhöhe sie auf der Seite des Computers oder lösche alte Backups.",
  stalled:
    "Der Computer war erreichbar, hat aber stundenlang keine Daten geschickt. Deshalb wurde das Backup beendet. Hilft ein neuer Versuch nicht, starte den Computer neu.",
  update_unsigned:
    "Es ist nicht bewiesen, dass die neue Version vom Hersteller kommt, deshalb wurde sie nicht installiert. Lege die Originaldateien einer Veröffentlichung auf den Server.",
  update_failed:
    "Die neue Version ließ sich nicht holen oder einsetzen. Der Computer arbeitet mit der bisherigen weiter. Versuche es noch einmal.",
  update_taken_back:
    "Die neue Version startete nicht oder erreichte den Server nicht, deshalb ist die bisherige wieder da. Die Backups gehen weiter wie vorher.",
  "detail.said": "Meldung: {detail}",
  "detail.code": "Code: {detail}",
  "detail.drive": "Es ist jetzt: {detail}",
  "detail.count": "Betroffen: {detail}",
  "detail.file": "Datei: {detail}",
  "detail.folder": "Ordner: {detail}",
  "detail.script": "Skript: {detail}",

  // Whole disks
  disk_missing:
    "Die Festplatte ist nicht da oder nicht eindeutig zu erkennen. Schließe sie an und versuche es noch einmal.",
  disk_in_use:
    "Die Festplatte wird gerade benutzt. Hänge sie aus, schließe Programme, die darauf zugreifen, und versuche es noch einmal.",
  disk_system:
    "Von dieser Festplatte läuft das System, deshalb wurde sie nicht beschrieben. Das geht nur mit dem Boot-Stick.",
  disk_no_rights:
    "Das Programm auf dem Computer darf nicht auf die Festplatte zugreifen. Installiere es dort noch einmal als Dienst.",
  disk_locked:
    "Ein Laufwerk auf der Festplatte ist mit BitLocker gesperrt. Entsperre es und versuche es noch einmal.",
  disk_partition_table:
    "Die Aufteilung der Festplatte in Partitionen ist beschädigt und lässt sich nicht lesen.",
  disk_unsupported: "Diese Art von Festplatte geht nicht.",
  disk_too_small:
    "Die Festplatte ist kleiner als die im Backup. Nimm eine, die mindestens so groß ist.",
  disk_sector:
    "Die Festplatte ist anders aufgebaut als die im Backup, ihre Sektoren haben eine andere Größe. Nimm eine andere. Das geht auch nicht, wenn das Backup die Sektorgröße nicht nennt.",
  disk_changed:
    "Die Festplatte wurde währenddessen verändert oder benutzt. Schließe Programme, die darauf zugreifen, und versuche es noch einmal.",
  disk_replaced:
    "Auf der Festplatte liegt eine andere Partitionstabelle als vorher. Prüfe, ob es die richtige ist.",
  disk_volume_live:
    "Dieses Laufwerk wurde gelesen, während es benutzt wurde. Dateien, die gerade offen waren, können darin unvollständig sein.",
  "detail.volume": "Laufwerk: {detail}",
};
