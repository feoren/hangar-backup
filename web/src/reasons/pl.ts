import type { Sentences } from "../reason";

export const pl: Sentences = {
  silent:
    "Komputer nie odzywał się przez dziesięć minut, więc kopia została zakończona. Sprawdź, czy jest włączony i podłączony do sieci.",
  server_stopped: "Serwer zatrzymał się w trakcie tworzenia kopii. Uruchom kopię jeszcze raz.",
  agent_stopped:
    "Komputer lub jego agent zatrzymał się w trakcie tworzenia kopii. Zacznie się ona od nowa sama.",
  hook_before_exit:
    "Skrypt przed kopią się nie powiódł, więc kopii nie ma. Obejrzyj go na komputerze.",
  hook_after_exit:
    "Wszystkie pliki są w kopii, ale skrypt po kopii się nie powiódł. Obejrzyj go na komputerze. Komputer sam spróbuje ponownie.",
  drive_moved:
    "Dysk ma teraz inną literę, więc nic z niego nie zostało skopiowane. Przywróć mu starą albo zmień foldery zadania.",
  drive_missing:
    "Dysk nie jest podłączony, więc nic z niego nie zostało skopiowane. Podłącz go, a znajdzie się w następnej kopii.",
  cancelled: "Kopia została anulowana.",
  server_unreachable:
    "Komputer nie mógł połączyć się z serwerem. Sprawdź sieć i czy serwer działa.",
  run_rejected: "Serwer nie przyjął gotowej kopii. Uruchom kopię jeszcze raz.",
  agent_failed:
    "Coś poszło nie tak w agencie na komputerze. Spróbuj ponownie; jeśli to się powtórzy, uruchom komputer od nowa.",
  pattern_unusable:
    "Jednego z wzorców tego, co jest pomijane, nie da się użyć. Popraw go w zadaniu.",
  all_empty:
    "Wybrane foldery są puste, dlatego nie ma nowej kopii. Najpierw sprawdź, czy dysk jest podłączony. Jeśli brakuje plików, odzyskaj je z wcześniejszej kopii.",
  nothing_readable:
    "Żadnego z wybranych folderów nie udało się odczytać w całości. Sprawdź, czy nadal istnieją i czy dają się otworzyć.",
  image_unreadable: "Nie udało się odczytać źródła obrazu. Sprawdź, czy nadal istnieje.",
  hook_before_failed:
    "Skrypt przed kopią nie dobiegł końca, więc kopii nie ma. Obejrzyj go na komputerze.",
  hook_after_failed:
    "Wszystkie pliki są w kopii, ale skrypt po kopii nie dobiegł końca. Obejrzyj go na komputerze. Komputer sam spróbuje ponownie.",
  hooks_unusable:
    "Folderu ze skryptami nie da się użyć. Sprawdź na komputerze, kto może w nim zapisywać.",
  unknown_job: "Komputer nie zna jeszcze tego zadania. Spróbuj ponownie za chwilę.",
  file_in_use: "Inny program używa tego pliku. Zamknij go przed następną kopią.",
  file_unreadable: "Nie udało się tego odczytać. Sprawdź uprawnienia na komputerze.",
  file_gone: "To zniknęło w trakcie tworzenia kopii.",
  file_changed: "Plik zmienił się podczas odczytu. W kopii jest ostatnia odczytana wersja.",
  file_too_large: "Plik jest za duży na jedną kopię.",
  file_in_cloud:
    "Plik jest tylko w chmurze. Zachowaj go też na komputerze, jeśli ma trafić do kopii.",
  folder_changed:
    "Folder zmienił się lub zniknął podczas odczytu. Sprawdź, czy dysk jest nadal podłączony.",
  link_not_followed:
    "Po drodze jest dowiązanie, które mogą zmienić inni. Dla bezpieczeństwa nie zostało użyte.",
  name_unusable: "Nazwy lub celu dowiązania nie da się zapisać w kopii. Zmień nazwę na komputerze.",
  name_reserved:
    "Ta nazwa jest zarezerwowana dla przywracania i nic z jej wnętrza nie trafia do kopii. Zmień nazwę folderu, jeśli jest twój.",
  path_excluded: "Samo zadanie to pomija. Zmień to, co jest pomijane, albo usuń folder z zadania.",
  path_is_link:
    "To tylko dowiązanie, więc do kopii trafia tylko ono. Wybierz folder, do którego prowadzi.",
  path_empty: "Nie ma tu nic do skopiowania.",
  other_platform:
    "Te pliki pochodzą z innego systemu i nie mogą trafić w to miejsce. Wybierz folder, do którego mają wrócić.",
  target_unusable: "Ten folder jest na tym komputerze nieprawidłowy. Wybierz inny.",
  restore_waits:
    "Wcześniejsze przywracanie czeka jeszcze na plik używany przez inny program. Zamknij ten program.",
  ended_early:
    "Przywracanie skończyło się, zanim wszystko wróciło. Uruchom je ponownie dla reszty.",
  disk_full: "Dysk jest pełny. Zwolnij miejsce i spróbuj ponownie.",
  server_disk_full:
    "Dysk serwera jest pełny. Zwolnij na nim miejsce, na przykład usuwając stare kopie, i utwórz kopię jeszcze raz.",
  backup_damaged: "Ta część kopii jest uszkodzona na serwerze. Weź ją z innej kopii.",
  not_in_backup: "Tego nie ma w kopii. Zajrzyj do wcześniejszej.",
  in_the_way: "W tym miejscu jest już coś innego. Przenieś to albo przywróć do innego folderu.",
  name_clash: "Dwie rzeczy z kopii miałyby tu tę samą nazwę. Przywróć je do różnych folderów.",
  too_deep:
    "Foldery są zagnieżdżone zbyt głęboko dla tego systemu. Przywróć do folderu położonego wyżej.",
  own_folder:
    "To miejsce należy do programu kopii zapasowych i nic tam nie wraca. Wybierz inny folder.",
  write_failed: "Nie udało się tego zapisać. Sprawdź uprawnienia i dysk.",
  link_other_platform: "To dowiązanie pochodzi z innego systemu i tutaj prowadzi donikąd.",
  attributes_not_set:
    "Plik wrócił, ale nie udało się ustawić jego właściciela, czasu lub atrybutów.",
  owner_not_kept:
    "Pliki wróciły, ale mają innego właściciela niż wcześniej. Sprawdź, kto może je otworzyć.",
  special_left_out:
    "Pliki wróciły, ale bez prawa do działania jako ich właściciel lub grupa. Ustaw je ponownie, jeśli potrzebuje go jakiś program.",
  made_above: "Brakowało folderu nadrzędnego i został utworzony. Sprawdź, kto może go otworzyć.",
  folder_open_to_all:
    "Każdy, kto może zalogować się na tym komputerze, może otworzyć ten folder. Sprawdź, czy tak ma być.",
  folder_of_another: "Ten folder należy do innego użytkownika. Sprawdź, czy tak ma być.",
  trial_too_large: "Plików jest za dużo lub są za duże na próbę.",
  trial_not_possible: "Próba nie była możliwa. To nic nie mówi o kopii.",
  trial_unproven:
    "Żaden z wybranych plików nie jest już na komputerze taki jak w kopii, więc nie było czego porównać. Jeśli to się powtarza, choć prawie nic nie zmieniasz, obejrzyj pliki na komputerze: zmienia je też oprogramowanie wymuszające okup.",
  trial_unanswered: "Komputer nie odpowiedział na próbę. Zostaw go włączonego przez jakiś czas.",
  no_space_for_trial: "Za mało wolnego miejsca na próbę. Zwolnij trochę miejsca na komputerze.",
  came_back_different:
    "Plik wrócił inny, niż jest w kopii. Zleć sprawdzenie zapisanych danych w ustawieniach.",
  image_target: "Obrazu nie da się zapisać w tym miejscu. Wybierz inne.",
  image_differs: "Zapisano coś innego, niż jest w kopii. Zapisz obraz jeszcze raz.",
  drive_removed:
    "Dysk został odłączony w trakcie tworzenia kopii, więc kopii nie ma. Podłącz go ponownie i zostaw do końca.",
  path_missing:
    "Brakuje folderu lub pliku z zadania: dysk nie jest podłączony albo coś usunięto lub zmieniono nazwę. Sprawdź zadanie.",
  hook_after_owed:
    "Skrypt po wcześniejszej kopii nie zakończył się jeszcze pomyślnie. Obejrzyj go na komputerze. Komputer sam spróbuje ponownie.",
  paused:
    "Komputer był wstrzymany zbyt długo, kopia nie mogła tyle czekać. Po pauzie zostanie utworzona sama.",
  quota:
    "Limit miejsca tego komputera został osiągnięty, dlatego nie zaczyna się nowa kopia. Zwiększ go na stronie komputera albo usuń stare kopie.",
  quota_reached:
    "Kopia przekroczyła limit miejsca tego komputera i dlatego została przerwana. Zwiększ go na stronie komputera albo usuń stare kopie.",
  stalled:
    "Komputer był osiągalny, ale przez wiele godzin nie wysłał danych, dlatego kopia została przerwana. Jeśli kolejna próba nie pomoże, uruchom komputer ponownie.",
  update_unsigned:
    "Nie ma dowodu, że nowa wersja pochodzi od producenta, dlatego jej nie zainstalowano. Umieść na serwerze oryginalne pliki wydania.",
  update_failed:
    "Nie udało się pobrać lub wstawić nowej wersji. Komputer działa dalej ze starą. Spróbuj jeszcze raz.",
  update_taken_back:
    "Nowa wersja nie ruszyła albo nie połączyła się z serwerem, dlatego wróciła stara. Kopie są tworzone jak dotąd.",
  "detail.said": "Komunikat: {detail}",
  "detail.code": "Kod wyjścia: {detail}",
  "detail.drive": "Teraz jest to: {detail}",
  "detail.count": "Dotyczy: {detail}",
  "detail.file": "Plik: {detail}",
  "detail.folder": "Folder: {detail}",
  "detail.script": "Skrypt: {detail}",

  // Whole disks
  disk_missing: "Dysku nie ma albo nie można go odróżnić od innego. Podłącz go i spróbuj ponownie.",
  disk_in_use:
    "Dysk jest używany. Odmontuj go, zamknij programy, które z niego korzystają, i spróbuj ponownie.",
  disk_system:
    "Z tego dysku działa system, dlatego nie został zapisany. Może to zrobić tylko pendrive ratunkowy.",
  disk_no_rights:
    "Program na komputerze nie ma dostępu do dysku. Zainstaluj go tam ponownie jako usługę.",
  disk_locked:
    "Wolumin na dysku jest zablokowany funkcją BitLocker. Odblokuj go i spróbuj ponownie.",
  disk_partition_table: "Tablica partycji dysku jest uszkodzona i nie można jej odczytać.",
  disk_unsupported: "Ten rodzaj dysku nie jest obsługiwany.",
  disk_too_small: "Dysk jest mniejszy niż ten w kopii. Użyj co najmniej tak samo dużego.",
  disk_sector:
    "Dysk jest zbudowany inaczej niż ten w kopii, jego sektory mają inny rozmiar. Użyj innego. Tak samo jest, gdy kopia nie podaje rozmiaru sektorów.",
  disk_changed:
    "W międzyczasie dysk został zmieniony lub był używany. Zamknij programy, które z niego korzystają, i spróbuj ponownie.",
  disk_replaced: "Dysk ma inną tablicę partycji niż wcześniej. Sprawdź, czy to właściwy dysk.",
  disk_volume_live:
    "Ten dysk był czytany w trakcie używania. Pliki, które były wtedy otwarte, mogą być niekompletne.",
  "detail.volume": "Dysk: {detail}",
};
