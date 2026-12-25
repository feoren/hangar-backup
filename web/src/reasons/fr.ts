import type { Sentences } from "../reason";

export const fr: Sentences = {
  silent:
    "L'ordinateur n'a pas répondu pendant dix minutes, la sauvegarde a donc été arrêtée. Vérifie qu'il est allumé et connecté au réseau.",
  server_stopped: "Le serveur s'est arrêté au milieu de la sauvegarde. Relance la sauvegarde.",
  agent_stopped:
    "L'ordinateur ou son agent s'est arrêté au milieu de la sauvegarde. Elle recommence d'elle-même.",
  hook_before_exit:
    "Le script avant la sauvegarde a échoué, il n'y a donc pas de sauvegarde. Regarde-le sur l'ordinateur.",
  hook_after_exit:
    "Tous les fichiers sont sauvegardés, mais le script après la sauvegarde a échoué. Regarde-le sur l'ordinateur. L'ordinateur réessaie de lui-même.",
  drive_moved:
    "Le lecteur a maintenant une autre lettre, rien de ce qu'il contient n'a donc été sauvegardé. Rends-lui l'ancienne ou change les dossiers de la tâche.",
  drive_missing:
    "Le lecteur n'est pas branché, rien de ce qu'il contient n'a donc été sauvegardé. Branche-le et il sera inclus dans la prochaine sauvegarde.",
  cancelled: "La sauvegarde a été annulée.",
  server_unreachable:
    "L'ordinateur n'a pas pu joindre le serveur. Vérifie le réseau et si le serveur fonctionne.",
  run_rejected: "Le serveur n'a pas accepté la sauvegarde terminée. Relance la sauvegarde.",
  agent_failed:
    "Quelque chose n'a pas marché dans l'agent de l'ordinateur. Réessaie ; si cela se reproduit, redémarre l'ordinateur.",
  pattern_unusable:
    "L'un des motifs de ce qui est exclu n'est pas utilisable. Corrige-le dans la tâche.",
  all_empty:
    "Les dossiers choisis sont vides, il n'y a donc pas de nouvelle sauvegarde. Vérifie d'abord si le lecteur est connecté. S'il manque des fichiers, récupère-les dans une sauvegarde précédente.",
  nothing_readable:
    "Aucun des dossiers choisis n'a pu être lu en entier. Vérifie s'ils sont toujours là et s'ils s'ouvrent.",
  image_unreadable: "La source de l'image n'a pas pu être lue. Vérifie si elle est toujours là.",
  hook_before_failed:
    "Le script avant la sauvegarde n'est pas allé jusqu'au bout, il n'y a donc pas de sauvegarde. Regarde-le sur l'ordinateur.",
  hook_after_failed:
    "Tous les fichiers sont sauvegardés, mais le script après la sauvegarde n'est pas allé jusqu'au bout. Regarde-le sur l'ordinateur. L'ordinateur réessaie de lui-même.",
  hooks_unusable:
    "Le dossier des scripts n'est pas utilisable. Vérifie sur l'ordinateur qui peut y écrire.",
  unknown_job: "L'ordinateur ne connaît pas encore cette tâche. Réessaie dans un instant.",
  file_in_use: "Un autre programme utilise le fichier. Ferme-le avant la prochaine sauvegarde.",
  file_unreadable: "La lecture n'a pas été possible. Vérifie les droits sur l'ordinateur.",
  file_gone: "Cela a disparu pendant la sauvegarde.",
  file_changed:
    "Le fichier a changé pendant la lecture. La dernière version lue est dans la sauvegarde.",
  file_too_large: "Le fichier est trop gros pour une sauvegarde.",
  file_in_cloud:
    "Le fichier se trouve seulement dans le cloud. Garde-le aussi sur l'ordinateur s'il doit être sauvegardé.",
  folder_changed:
    "Le dossier a changé ou disparu pendant la lecture. Vérifie si le lecteur est toujours branché.",
  link_not_followed:
    "Sur le chemin se trouve un lien que d'autres peuvent modifier. Par sécurité, il n'a pas été suivi.",
  name_unusable:
    "Un nom ou la cible d'un lien ne peut pas être enregistré dans une sauvegarde. Renomme-le sur l'ordinateur.",
  name_reserved:
    "Ce nom est réservé aux restaurations, rien de ce qu'il contient n'est sauvegardé. Renomme le dossier s'il est à toi.",
  path_excluded:
    "La tâche elle-même l'exclut. Change ce qui est exclu ou retire le dossier de la tâche.",
  path_is_link:
    "Ce n'est qu'un lien, seul le lien est donc sauvegardé. Choisis le dossier auquel il mène.",
  path_empty: "Il n'y a rien à sauvegarder ici.",
  other_platform:
    "Ces fichiers viennent d'un autre système et ne peuvent pas aller à cet endroit. Choisis un dossier où les restaurer.",
  target_unusable: "Le dossier n'est pas valide sur cet ordinateur. Choisis-en un autre.",
  restore_waits:
    "Une restauration précédente attend encore un fichier utilisé par un autre programme. Ferme ce programme.",
  ended_early:
    "La restauration s'est terminée avant que tout soit revenu. Relance-la pour le reste.",
  disk_full: "Le lecteur est plein. Fais de la place et réessaie.",
  server_disk_full:
    "Le disque du serveur est plein. Fais-y de la place, par exemple en supprimant d'anciennes sauvegardes, puis sauvegarde à nouveau.",
  backup_damaged:
    "Cette partie de la sauvegarde est endommagée sur le serveur. Prends-la dans une autre sauvegarde.",
  not_in_backup: "Ce n'est pas dans la sauvegarde. Regarde dans une sauvegarde plus ancienne.",
  in_the_way:
    "Il y a déjà autre chose à cet endroit. Déplace-le ou restaure dans un autre dossier.",
  name_clash:
    "Deux éléments de la sauvegarde auraient ici le même nom. Restaure-les dans des dossiers différents.",
  too_deep:
    "Les dossiers sont imbriqués trop profondément pour ce système. Restaure dans un dossier plus haut.",
  own_folder:
    "Cet endroit appartient au programme de sauvegarde, rien n'y est restauré. Choisis un autre dossier.",
  write_failed: "L'écriture n'a pas été possible. Vérifie les droits et le lecteur.",
  link_other_platform: "Ce lien vient d'un autre système et ne mène nulle part ici.",
  attributes_not_set:
    "Le fichier est revenu, mais son propriétaire, sa date ou ses attributs n'ont pas pu être définis.",
  owner_not_kept:
    "Les fichiers sont revenus, mais ils ont un autre propriétaire qu'avant. Vérifie qui peut les ouvrir.",
  special_left_out:
    "Les fichiers sont revenus, mais sans le droit de s'exécuter comme leur propriétaire ou leur groupe. Remets-le si un programme en a besoin.",
  made_above: "Un dossier parent manquait et a été créé. Vérifie qui peut l'ouvrir.",
  folder_open_to_all:
    "Toute personne pouvant se connecter à cet ordinateur peut ouvrir le dossier. Vérifie si cela te convient.",
  folder_of_another: "Le dossier appartient à un autre utilisateur. Vérifie si cela te convient.",
  trial_too_large: "Les fichiers sont trop nombreux ou trop gros pour un essai.",
  trial_not_possible: "L'essai n'a pas été possible. Cela ne dit rien de la sauvegarde.",
  trial_unproven:
    "Aucun des fichiers choisis n'est encore sur l'ordinateur tel qu'il est dans la sauvegarde, il n'y avait donc rien à comparer. Si cela se répète alors que tu n'as presque rien changé, regarde les fichiers sur l'ordinateur : un rançongiciel les modifie aussi.",
  trial_unanswered: "L'ordinateur n'a pas répondu à l'essai. Laisse-le allumé un moment.",
  no_space_for_trial:
    "Il n'y a pas assez d'espace libre pour un essai. Fais un peu de place sur l'ordinateur.",
  came_back_different:
    "Le fichier est revenu différent de ce qu'il est dans la sauvegarde. Fais vérifier les données enregistrées dans les réglages.",
  image_target: "L'image ne peut pas être écrite à cet endroit. Choisis-en un autre.",
  image_differs:
    "Ce qui a été écrit n'est pas ce que contient la sauvegarde. Réécris l'image encore une fois.",
  drive_removed:
    "Le lecteur a été débranché pendant la sauvegarde, il n'y a donc pas de sauvegarde. Rebranche-le et laisse-le jusqu'à la fin.",
  path_missing:
    "Un dossier ou un fichier de la tâche n'est pas là : son lecteur n'est pas branché, ou il a été supprimé ou renommé. Vérifie la tâche.",
  hook_after_owed:
    "Le script après une sauvegarde précédente ne s'est pas encore bien terminé. Regarde-le sur l'ordinateur. L'ordinateur réessaie de lui-même.",
  paused:
    "L'ordinateur est resté trop longtemps en pause, la sauvegarde ne pouvait pas attendre autant. Elle se fait d'elle-même après la pause.",
  quota:
    "La limite d'espace de cet ordinateur est atteinte, aucune nouvelle sauvegarde ne démarre donc. Augmente-la sur la page de l'ordinateur ou supprime d'anciennes sauvegardes.",
  quota_reached:
    "La sauvegarde a dépassé la limite d'espace de cet ordinateur et a donc été arrêtée. Augmente-la sur la page de l'ordinateur ou supprime d'anciennes sauvegardes.",
  stalled:
    "L'ordinateur était joignable, mais n'a envoyé aucune donnée pendant des heures. La sauvegarde a donc été arrêtée. Si un nouvel essai n'aide pas, redémarre l'ordinateur.",
  update_unsigned:
    "Rien ne prouve que la nouvelle version vient de l'éditeur, elle n'a donc pas été installée. Mets sur le serveur les fichiers originaux d'une version publiée.",
  update_failed:
    "La nouvelle version n'a pas pu être récupérée ou mise en place. L'ordinateur continue avec l'ancienne. Réessaie.",
  update_taken_back:
    "La nouvelle version n'a pas démarré ou n'a pas atteint le serveur, l'ancienne est donc revenue. Les sauvegardes continuent comme avant.",
  "detail.said": "Message : {detail}",
  "detail.code": "Code de sortie : {detail}",
  "detail.drive": "C'est maintenant : {detail}",
  "detail.count": "Concernés : {detail}",
  "detail.file": "Fichier : {detail}",
  "detail.folder": "Dossier : {detail}",
  "detail.script": "Script : {detail}",

  // Whole disks
  disk_missing: "Le disque n'est pas là ou ne se distingue pas d'un autre. Branche-le et réessaie.",
  disk_in_use:
    "Le disque est utilisé. Démonte-le, ferme les programmes qui s'en servent et réessaie.",
  disk_system:
    "Le système tourne depuis ce disque, il n'a donc pas été écrit. Seule la clé de secours peut le faire.",
  disk_no_rights:
    "Le programme de l'ordinateur n'a pas le droit d'accéder au disque. Installe-le de nouveau comme service.",
  disk_locked: "Un lecteur du disque est verrouillé par BitLocker. Déverrouille-le et réessaie.",
  disk_partition_table: "La table de partitions du disque est endommagée et illisible.",
  disk_unsupported: "Ce type de disque n'est pas pris en charge.",
  disk_too_small:
    "Le disque est plus petit que celui de la sauvegarde. Prends-en un au moins aussi grand.",
  disk_sector:
    "Le disque est construit autrement que celui de la sauvegarde, ses secteurs ont une autre taille. Prends-en un autre. C'est aussi le cas quand la sauvegarde n'indique pas la taille des secteurs.",
  disk_changed:
    "Le disque a été modifié ou utilisé entre-temps. Ferme les programmes qui s'en servent et réessaie.",
  disk_replaced:
    "Le disque a une autre table de partitions qu'auparavant. Vérifie que c'est le bon.",
  disk_volume_live:
    "Ce lecteur a été lu pendant son utilisation. Les fichiers alors ouverts peuvent y être incomplets.",
  "detail.volume": "Lecteur : {detail}",
};
