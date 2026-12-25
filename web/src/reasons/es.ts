import type { Sentences } from "../reason";

export const es: Sentences = {
  silent:
    "El equipo no ha dado señales durante diez minutos, así que la copia se ha terminado. Comprueba que esté encendido y conectado a la red.",
  server_stopped: "El servidor se detuvo en mitad de la copia. Inicia la copia de nuevo.",
  agent_stopped:
    "El equipo o su agente se detuvo en mitad de la copia. Volverá a empezar por sí sola.",
  hook_before_exit:
    "El script anterior a la copia ha fallado, así que no hay copia. Revísalo en el equipo.",
  hook_after_exit:
    "Todos los archivos están copiados, pero el script posterior a la copia ha fallado. Revísalo en el equipo. El equipo lo vuelve a intentar por sí solo.",
  drive_moved:
    "La unidad tiene ahora otra letra, así que no se ha copiado nada de ella. Devuélvele la letra anterior o cambia las carpetas de la tarea.",
  drive_missing:
    "La unidad no está conectada, así que no se ha copiado nada de ella. Conéctala y se incluirá en la próxima copia.",
  cancelled: "La copia se ha cancelado.",
  server_unreachable:
    "El equipo no ha podido conectar con el servidor. Comprueba la red y si el servidor está en marcha.",
  run_rejected: "El servidor no ha aceptado la copia terminada. Inicia la copia de nuevo.",
  agent_failed:
    "Algo ha fallado en el agente del equipo. Inténtalo otra vez; si se repite, reinicia el equipo.",
  pattern_unusable: "Uno de los patrones de lo que se excluye no sirve. Corrígelo en la tarea.",
  all_empty:
    "Las carpetas elegidas están vacías, por eso no hay una copia nueva. Comprueba primero si la unidad está conectada. Si faltan archivos, recupéralos de una copia anterior.",
  nothing_readable:
    "Ninguna de las carpetas elegidas se ha podido leer entera. Comprueba si siguen ahí y si se pueden abrir.",
  image_unreadable: "No se ha podido leer el origen de la imagen. Comprueba si sigue ahí.",
  hook_before_failed:
    "El script anterior a la copia no llegó hasta el final, así que no hay copia. Revísalo en el equipo.",
  hook_after_failed:
    "Todos los archivos están copiados, pero el script posterior a la copia no llegó hasta el final. Revísalo en el equipo. El equipo lo vuelve a intentar por sí solo.",
  hooks_unusable:
    "La carpeta de los scripts no se puede usar. Comprueba en el equipo quién puede escribir en ella.",
  unknown_job: "El equipo todavía no conoce esta tarea. Inténtalo de nuevo en un momento.",
  file_in_use: "Otro programa está usando el archivo. Ciérralo antes de la próxima copia.",
  file_unreadable: "No se ha podido leer. Comprueba los permisos en el equipo.",
  file_gone: "Ha desaparecido mientras se hacía la copia.",
  file_changed: "El archivo cambió mientras se leía. En la copia está la última versión leída.",
  file_too_large: "El archivo es demasiado grande para una copia.",
  file_in_cloud:
    "El archivo está solo en la nube. Consérvalo también en el equipo si quieres que se copie.",
  folder_changed:
    "La carpeta cambió o desapareció mientras se leía. Comprueba si la unidad sigue conectada.",
  link_not_followed:
    "En el camino hay un enlace que otros pueden cambiar. Por seguridad no se ha seguido.",
  name_unusable:
    "Un nombre o el destino de un enlace no se puede guardar en una copia. Cámbiale el nombre en el equipo.",
  name_reserved:
    "Este nombre está reservado para las restauraciones y nada de lo que contiene se copia. Cambia el nombre de la carpeta si es tuya.",
  path_excluded:
    "La propia tarea lo excluye. Cambia lo que se excluye o quita la carpeta de la tarea.",
  path_is_link:
    "Es solo un enlace, así que solo se copia el enlace. Elige la carpeta a la que lleva.",
  path_empty: "Aquí no hay nada que copiar.",
  other_platform:
    "Estos archivos vienen de otro sistema y no pueden ir a este lugar. Elige una carpeta donde restaurarlos.",
  target_unusable: "La carpeta no es válida en este equipo. Elige otra.",
  restore_waits:
    "Una restauración anterior sigue esperando un archivo que usa otro programa. Cierra ese programa.",
  ended_early:
    "La restauración terminó antes de recuperarlo todo. Iníciala otra vez para el resto.",
  disk_full: "La unidad está llena. Libera espacio e inténtalo de nuevo.",
  server_disk_full:
    "El disco del servidor está lleno. Libera espacio allí, por ejemplo borrando copias antiguas, y vuelve a hacer la copia.",
  backup_damaged: "Esta parte de la copia está dañada en el servidor. Recupérala de otra copia.",
  not_in_backup: "Esto no está en la copia. Mira en una anterior.",
  in_the_way: "En este lugar ya hay otra cosa. Muévela o restaura en otra carpeta.",
  name_clash:
    "Dos elementos de la copia tendrían aquí el mismo nombre. Restáuralos en carpetas distintas.",
  too_deep:
    "Las carpetas están anidadas a demasiada profundidad para este sistema. Restaura en una carpeta de un nivel superior.",
  own_folder:
    "Este lugar pertenece al programa de copias y ahí no se restaura nada. Elige otra carpeta.",
  write_failed: "No se ha podido escribir. Comprueba los permisos y la unidad.",
  link_other_platform: "Este enlace viene de otro sistema y aquí no lleva a ninguna parte.",
  attributes_not_set:
    "El archivo está recuperado, pero no se han podido fijar su propietario, su hora o sus atributos.",
  owner_not_kept:
    "Los archivos están recuperados, pero tienen otro propietario que antes. Comprueba quién puede abrirlos.",
  special_left_out:
    "Los archivos están recuperados, pero sin el permiso de ejecutarse como su propietario o su grupo. Ponlo de nuevo si algún programa lo necesita.",
  made_above: "Faltaba una carpeta superior y se ha creado. Comprueba quién puede abrirla.",
  folder_open_to_all:
    "Cualquiera que pueda iniciar sesión en este equipo puede abrir la carpeta. Comprueba si te parece bien.",
  folder_of_another: "La carpeta pertenece a otro usuario. Comprueba si te parece bien.",
  trial_too_large: "Los archivos son demasiados o demasiado grandes para una prueba.",
  trial_not_possible: "No se ha podido hacer la prueba. Eso no dice nada de la copia.",
  trial_unproven:
    "Ninguno de los archivos elegidos sigue en el equipo tal como está en la copia, así que no había nada que comparar. Si ocurre a menudo aunque apenas hayas cambiado nada, revisa los archivos del equipo: el software de rescate también los modifica.",
  trial_unanswered: "El equipo no respondió a la prueba. Déjalo encendido un rato.",
  no_space_for_trial:
    "No hay suficiente espacio libre para una prueba. Libera algo de espacio en el equipo.",
  came_back_different:
    "El archivo volvió distinto de como está en la copia. Haz comprobar los datos guardados en los ajustes.",
  image_target: "La imagen no se puede escribir en este lugar. Elige otro.",
  image_differs: "Lo que se ha escrito no es lo que contiene la copia. Escribe la imagen otra vez.",
  drive_removed:
    "La unidad se desconectó durante la copia, así que no hay copia. Vuelve a conectarla y déjala conectada hasta el final.",
  path_missing:
    "Falta una carpeta o un archivo de la tarea: la unidad no está conectada, o se eliminó o cambió de nombre. Revisa la tarea.",
  hook_after_owed:
    "El script posterior a una copia anterior aún no ha terminado bien. Revísalo en el equipo. El equipo lo vuelve a intentar por sí solo.",
  paused:
    "El equipo estuvo en pausa demasiado tiempo y la copia no podía esperar tanto. Se hace sola después de la pausa.",
  quota:
    "Se ha alcanzado el límite de espacio de este equipo, por eso no empieza ninguna copia nueva. Súbelo en la página del equipo o borra copias antiguas.",
  quota_reached:
    "La copia superó el límite de espacio de este equipo y por eso se detuvo. Súbelo en la página del equipo o borra copias antiguas.",
  stalled:
    "El equipo respondía, pero no envió datos durante horas, por eso se detuvo la copia. Si otro intento no ayuda, reinicia el equipo.",
  update_unsigned:
    "No está demostrado que la versión nueva venga del fabricante, por eso no se instaló. Pon en el servidor los archivos originales de una versión publicada.",
  update_failed:
    "La versión nueva no se pudo descargar o colocar. El equipo sigue trabajando con la anterior. Inténtalo de nuevo.",
  update_taken_back:
    "La versión nueva no arrancó o no llegó al servidor, por eso ha vuelto la anterior. Las copias siguen como antes.",
  "detail.said": "Mensaje: {detail}",
  "detail.code": "Código de salida: {detail}",
  "detail.drive": "Ahora es: {detail}",
  "detail.count": "Afectados: {detail}",
  "detail.file": "Archivo: {detail}",
  "detail.folder": "Carpeta: {detail}",
  "detail.script": "Script: {detail}",

  // Whole disks
  disk_missing:
    "El disco no está o no se puede distinguir de otro. Conéctalo e inténtalo de nuevo.",
  disk_in_use:
    "El disco se está usando. Desmóntalo, cierra los programas que lo usan e inténtalo de nuevo.",
  disk_system:
    "El sistema funciona desde este disco, por eso no se ha escrito. Solo puede hacerlo el USB de arranque.",
  disk_no_rights:
    "El programa del equipo no tiene permiso para acceder al disco. Instálalo allí de nuevo como servicio.",
  disk_locked:
    "Una unidad del disco está bloqueada con BitLocker. Desbloquéala e inténtalo de nuevo.",
  disk_partition_table: "La tabla de particiones del disco está dañada y no se puede leer.",
  disk_unsupported: "Este tipo de disco no es compatible.",
  disk_too_small:
    "El disco es más pequeño que el de la copia. Usa uno que sea al menos igual de grande.",
  disk_sector:
    "El disco no está construido como el de la copia: sus sectores tienen otro tamaño. Usa otro. Tampoco es posible si la copia no indica el tamaño de los sectores.",
  disk_changed:
    "El disco se ha cambiado o usado mientras tanto. Cierra los programas que lo usan e inténtalo de nuevo.",
  disk_replaced:
    "El disco tiene una tabla de particiones distinta a la de antes. Comprueba que sea el correcto.",
  disk_volume_live:
    "Esta unidad se leyó mientras se usaba. Los archivos que estaban abiertos pueden estar incompletos.",
  "detail.volume": "Unidad: {detail}",
};
