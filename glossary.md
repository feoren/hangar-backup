# Glossary

One English term per German domain term. Code, comments and documentation use these terms only.

| German | English | Note |
| --- | --- | --- |
| Server | server | keeps the backups and serves the web interface |
| Weboberfläche | web interface | |
| Agent | agent | the program on a device; not an AI agent |
| Gerät | device | a computer with a connected agent |
| Einladung | invite | connects a device, works once |
| Installationsprogramm | installer | the Windows agent with an invite appended; a double click installs and connects |
| Anhang der Einladung | tag | the invite behind the last byte of the installer, never copied on installing |
| Fingerabdruck | fingerprint | SHA-256 of the server's certificate, part of the invite |
| Einrichtungscode | setup code | from the server's log, sets the first password |
| Auftrag | job | what is backed up, when and how long it is kept |
| Lauf | run | one execution of a job |
| Sicherung, Stand | snapshot | what a successful run leaves behind; lists every file |
| Vollbackup | full backup | `BackupKind::Full` |
| Inkrementelles Backup | incremental backup | changes since the last successful backup |
| Differenzielles Backup | differential backup | changes since the last successful full backup |
| Methode | method | what a job makes between its full backups: incremental or differential ones, fixed when it is created |
| Befehl | command | what the server asks a device to do, such as a run |
| Bericht | report | warnings and message at the end of a run, encrypted |
| Vergleichsstand | baseline | the snapshot a run compares with |
| Abgebrochener Lauf | broken run | ended by the line or the server, not by the admin |
| Fortsetzen | resume | a new run takes over what a broken one had listed |
| Block | chunk | piece of a file's content, stored once |
| Dateiliste | file list | all entries of a snapshot, stored in pages |
| Seite | page | part of a file list |
| Objekt | object | an encrypted file in the store: a chunk or a page |
| Aufbewahrung | retention | which snapshots stay |
| Aufräumen | sweep | deletes chunks and pages no snapshot uses |
| Wiederherstellen | restore | |
| Beide behalten | keep both | `Existing::KeepBoth`: what is there stays, the file from the backup comes beside it as a copy |
| Kopie (beim Wiederherstellen) | copy | the file from the backup under a new name such as `Report (restored 2026-12-17).docx`, made by keep both; the word is the interface's language, the day is that of the order |
| Suche | search | looks through the names of a whole snapshot |
| Probe | trial | a few files are restored into a closed folder of the agent, compared with the backup and deleted again; one that could not run says nothing about the backup |
| Besitznachweis | proof | before a trial the device shows for each file that it still has it as it was backed up; without it the server hands out nothing |
| Änderung | change | what is new, changed or deleted between two snapshots of a job |
| Vorschau | preview | shows a picture, a PDF or a text from a snapshot without a download |
| Umzug | move | the jobs of a device go to another one, with their files if wanted; the old device and its backups stay as they are |
| Angehaltener Auftrag | held job | off after a move until its files are restored |
| Verzeichnis einer Sicherung | manifest | encrypted file with all the database knows about a snapshot |
| Dienst | service | the agent started by the system, with system rights, for the files of every user |
| Symbol | icon | beside the clock, `tray/`; shows the status |
| Statusfenster | status window | opens with a click on the icon: state, start of a backup, jobs, chart, history |
| Journal | journal | what the agent writes for the status window: job names and the last backups, no paths |
| Status | status | how the backups of a device stand: saved, missing, failed, running or idle |
| Zeitplan | schedule | when a job runs, by the clock of the device |
| Nachholen | catch up | one backup for all the times that passed while the device was off |
| Hauptschlüssel | master key | in `/config`, opens the backups |
| Wiederherstellungsschlüssel | recovery key | the master key as the admin saves it |
| Abbild | image | a file or disk read as one run of bytes and backed up block by block (ADR 0005); a job has one or files, never both |
| Abbildblock | block | a piece of an image of fixed size, 1 MiB, the last of a part shorter; it is a chunk of the store or zeros. Not the German "Block" of a file, which is a chunk |
| Abbildteil | part | a run of bytes of an image that has a length of its own: one source now, later one partition each |
| Blockliste | block list | what a file list is to files: the blocks of an image in pages |
| Festplattenkennung | disk identity | serial number and size; what a whole disk is found by |
| Boot-Stick | boot stick | the live system that writes the image of a disk back without the installed system |
| Rettungscode | rescue code | 32 characters that let a boot stick read one computer's images; works once, for an hour |
| Rettungssitzung | rescue session | what a rescue code opens: 24 hours, reading only, the images of one computer |
| Benachrichtigung | notice | mail, ntfy or webhook message of the server; never names a file |
| Prüfung | check | the server reads everything the backups need and names damage |
| Zweite Kopie | second copy | the encrypted store once more, in a folder or an S3 bucket |
| Bekannter Browser | known browser | one a person signed in with before; its wrong passwords and codes are counted apart |
| Sitzungsgeheimnis | session secret | belongs to the session of one tab beside the cookie, which alone opens nothing |
| Ticket | ticket | lets the browser load one address by itself, once and within a minute; also what the agent reads a file of a trial with |
| Stille Lücke | concern | the backups succeed and yet lack something: a folder is suddenly empty, or nothing new comes for weeks; holds nothing back |
| Notfallübung | emergency drill | five steps, now and then, that show whether everything is at hand for a restore |
| Aussehen (eines Computers) | look | group, icon, colour and place of a computer in the web interface, the same for everybody |
| Alarm | alarm | unusually many files changed at once; holds back the retention of the job |
| Festgehaltenes Backup | kept backup | has a label and is never deleted by a rule |
| Zweiter Faktor | second factor | code of an app beside the password |
| Notfallcode | recovery code | stands in for the second factor once; not the recovery key |
| Passkey | passkey | key a device or a password manager holds; signs in instead of password and code, and nothing else |
| Programm vor oder nach dem Backup | hook | lies in the hook folder of the device, only named in the job |
| Rücksicht | limits | upload rate, waiting on battery or a metered connection |
| Frühere Version | version | one state of a file over all backups of a device |
| Pause (eines Computers) | pause | a computer makes no backups for a while; a running one is held and goes on later |
| Pausierter Auftrag | paused job | turned off by the admin: neither its schedule nor its drive starts it, by hand it still runs |
| Vorschlag | suggestion | a usual folder or a drive the agent found, for a new job; hidden for good when nobody wants to hear of it |
| Sichern beim Anstecken | on connect | a job begins once its drive is there, known by the id of the volume and not by its letter |
| Vorlage (für Skripte) | hook template | a pair of programs before and after a backup for a database or Docker, written at the device |
| Grund | reason | code beside a message, so that the interface says it in the language of the admin |
| Speichergrenze (eines Computers) | quota | what its backups may take; above it no new one begins, nothing is deleted |
| Aufwecken | wake | the computer wakes from sleep for its schedule |
| Lebenszeichen | heartbeat | regular call to a monitoring service (Überwachungsdienst) while the store works; its absence means an outage |
| Wochenbericht | weekly report | notice once a week with how the backups went |
| Signatur des Agenten | signed program | proves that a new agent comes from the maker of the releases, not only from the server |
| Admin | admin | the one person who may do everything |
| Mitglied | member | signs in with a name; sees, restores and downloads only from the devices given to them |
| Freigabe (eines Computers) | given device | the admin gave it to a member |
| Geteilter Link | share | a link that gives one file or folder of a backup to somebody without an account, for a time and a number of downloads, with a password if wanted |
| Export | export | a folder or a whole backup as one file, encrypted with a password of its own, to take along; the agent opens it with `open-export` |
| Gast | guest | whoever has such a link; not a member |
| Einladung (eines Mitglieds) | member invite | link with a code that works once, to set the own password; not the invite of a device |
| Protokoll | activity | who did what, for the admin; never names a file |
| Schutzfrist | lock period | for so many days nobody and nothing deletes a backup |
| Computer trennen | detach | its access ends, its backups stay |
| Notfallblatt | emergency sheet | one page to print: where the server is, what is backed up and what to do in which case |
| Schutz-Check | protection check | the points on the overview that say what the protection of the backups still lacks |
| Auftrag übertragen | transfer a job | make the same job on other computers; the original stays |
| Zeitleiste | timeline | a slider through all backups of a job, or all versions of a file; stays in the same folder |
| Vergleich (zweier Stände einer Datei) | comparison | texts beside each other, pictures one over the other; the job's comparison state is the baseline |
| Speicherkarte | storage map | what takes the most space as areas, the other view of the same list |
| Gruppe (von Computern) | group | a name computers share, under which they stand together on the overview |
| Aussehen (eines Computers) | look | its group, symbol, color and position, the same for everyone |
| Ansicht (der Übersicht) | view | size, order and hidden cards, remembered by one browser |
| Vorschau (eines Backups) | size preview | how many files and how much data the chosen folders hold, and how long the first backup takes; counted by the agent |
| Ausschluss-Gruppe | exclude group | patterns that are left out together with one tick, for example "Temporary files" |
| Einrichten | first steps | the way from the password to the first backup, at `/start` |
| Passkey | passkey | signs in with the finger, the face or the PIN of a device instead of the password |
| Export zum Mitnehmen | export | a backup or a folder of it as one encrypted file that opens without the server |
| Messen | measure | counts what folders of a device would take in a backup, without reading a file |
| Prüfen vor dem Löschen | cover | whether everything in a folder is in the newest backups just as it is there now; `covered` / `uncovered` |
| Vorausgezählt | expected | how many files and bytes a running backup will go through |
