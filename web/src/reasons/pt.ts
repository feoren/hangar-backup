import type { Sentences } from "../reason";

export const pt: Sentences = {
  silent:
    "O computador não deu sinal durante dez minutos, por isso a cópia foi terminada. Verifica se está ligado e na rede.",
  server_stopped: "O servidor parou a meio da cópia. Inicia a cópia outra vez.",
  agent_stopped: "O computador ou o seu agente parou a meio da cópia. Ela recomeça sozinha.",
  hook_before_exit:
    "O script antes da cópia falhou, por isso não há cópia. Vê o que se passa com ele no computador.",
  hook_after_exit:
    "Todos os ficheiros estão copiados, mas o script depois da cópia falhou. Vê o que se passa com ele no computador. O computador volta a tentar por si.",
  drive_moved:
    "A unidade tem agora outra letra, por isso nada foi copiado de lá. Devolve-lhe a letra antiga ou muda as pastas da tarefa.",
  drive_missing:
    "A unidade não está ligada, por isso nada foi copiado de lá. Liga-a e fica incluída na próxima cópia.",
  cancelled: "A cópia foi cancelada.",
  server_unreachable:
    "O computador não conseguiu chegar ao servidor. Verifica a rede e se o servidor está a funcionar.",
  run_rejected: "O servidor não aceitou a cópia terminada. Inicia a cópia outra vez.",
  agent_failed:
    "Algo correu mal no agente do computador. Tenta de novo; se voltar a acontecer, reinicia o computador.",
  pattern_unusable: "Um dos padrões do que fica de fora não pode ser usado. Corrige-o na tarefa.",
  all_empty:
    "As pastas escolhidas estão vazias, por isso não há uma nova cópia. Verifica primeiro se a unidade está ligada. Se faltarem ficheiros, recupera-os de uma cópia anterior.",
  nothing_readable:
    "Nenhuma das pastas escolhidas pôde ser lida por completo. Verifica se ainda existem e se abrem.",
  image_unreadable: "Não foi possível ler a origem da imagem. Verifica se ainda existe.",
  hook_before_failed:
    "O script antes da cópia não chegou ao fim, por isso não há cópia. Vê o que se passa com ele no computador.",
  hook_after_failed:
    "Todos os ficheiros estão copiados, mas o script depois da cópia não chegou ao fim. Vê o que se passa com ele no computador. O computador volta a tentar por si.",
  hooks_unusable:
    "A pasta dos scripts não pode ser usada. Verifica no computador quem pode escrever nela.",
  unknown_job: "O computador ainda não conhece esta tarefa. Tenta de novo daqui a pouco.",
  file_in_use: "Outro programa está a usar o ficheiro. Fecha-o antes da próxima cópia.",
  file_unreadable: "Não foi possível ler. Verifica as permissões no computador.",
  file_gone: "Desapareceu enquanto a cópia era feita.",
  file_changed: "O ficheiro mudou enquanto era lido. Na cópia está a última versão lida.",
  file_too_large: "O ficheiro é demasiado grande para uma cópia.",
  file_in_cloud:
    "O ficheiro está só na nuvem. Guarda-o também no computador se quiseres que seja copiado.",
  folder_changed:
    "A pasta mudou ou desapareceu enquanto era lida. Verifica se a unidade ainda está ligada.",
  link_not_followed:
    "No caminho há uma ligação que outros podem alterar. Por segurança, não foi seguida.",
  name_unusable:
    "Um nome ou o destino de uma ligação não pode ser guardado numa cópia. Muda-lhe o nome no computador.",
  name_reserved:
    "Este nome está reservado para restauros e nada do que contém é copiado. Muda o nome da pasta se for tua.",
  path_excluded:
    "A própria tarefa deixa isto de fora. Muda o que fica de fora ou tira a pasta da tarefa.",
  path_is_link: "É apenas uma ligação, por isso só ela é copiada. Escolhe a pasta a que leva.",
  path_empty: "Aqui não há nada para copiar.",
  other_platform:
    "Estes ficheiros vêm de outro sistema e não podem ir para este lugar. Escolhe uma pasta onde os restaurar.",
  target_unusable: "A pasta não é válida neste computador. Escolhe outra.",
  restore_waits:
    "Um restauro anterior ainda espera por um ficheiro que outro programa está a usar. Fecha esse programa.",
  ended_early: "O restauro terminou antes de tudo voltar. Inicia-o outra vez para o resto.",
  disk_full: "A unidade está cheia. Liberta espaço e tenta de novo.",
  server_disk_full:
    "O disco do servidor está cheio. Liberta espaço lá, por exemplo eliminando cópias antigas, e volta a fazer a cópia.",
  backup_damaged: "Esta parte da cópia está danificada no servidor. Vai buscá-la a outra cópia.",
  not_in_backup: "Isto não está na cópia. Procura numa anterior.",
  in_the_way: "Neste lugar já está outra coisa. Move-a ou restaura para outra pasta.",
  name_clash:
    "Dois elementos da cópia teriam aqui o mesmo nome. Restaura-os para pastas diferentes.",
  too_deep:
    "As pastas estão demasiado aninhadas para este sistema. Restaura para uma pasta mais acima.",
  own_folder:
    "Este lugar pertence ao programa de cópias e nada é restaurado para lá. Escolhe outra pasta.",
  write_failed: "Não foi possível escrever. Verifica as permissões e a unidade.",
  link_other_platform: "Esta ligação vem de outro sistema e aqui não leva a lado nenhum.",
  attributes_not_set:
    "O ficheiro voltou, mas não foi possível definir o proprietário, a hora ou os atributos.",
  owner_not_kept: "Os ficheiros voltaram, mas têm outro proprietário. Verifica quem os pode abrir.",
  special_left_out:
    "Os ficheiros voltaram, mas sem a permissão de serem executados como o seu proprietário ou grupo. Define-a de novo se algum programa precisar dela.",
  made_above: "Faltava uma pasta acima e foi criada. Verifica quem a pode abrir.",
  folder_open_to_all:
    "Qualquer pessoa que possa iniciar sessão neste computador pode abrir a pasta. Verifica se está bem assim.",
  folder_of_another: "A pasta pertence a outro utilizador. Verifica se está bem assim.",
  trial_too_large: "Os ficheiros são demasiados ou demasiado grandes para um teste.",
  trial_not_possible: "Não foi possível fazer o teste. Isso nada diz sobre a cópia.",
  trial_unproven:
    "Nenhum dos ficheiros escolhidos está ainda no computador tal como está na cópia, por isso não havia nada para comparar. Se isto se repetir embora quase nada tenhas mudado, vê os ficheiros no computador: o ransomware também os altera.",
  trial_unanswered: "O computador não respondeu ao teste. Deixa-o ligado durante algum tempo.",
  no_space_for_trial:
    "Não há espaço livre suficiente para um teste. Liberta algum espaço no computador.",
  came_back_different:
    "O ficheiro voltou diferente do que está na cópia. Manda verificar os dados guardados nas definições.",
  image_target: "A imagem não pode ser escrita neste lugar. Escolhe outro.",
  image_differs: "O que foi escrito não é o que a cópia contém. Escreve a imagem outra vez.",
  drive_removed:
    "A unidade foi retirada durante a cópia, por isso não há cópia. Liga-a de novo e deixa-a ligada até ao fim.",
  path_missing:
    "Falta uma pasta ou um ficheiro da tarefa: a unidade não está ligada, ou foi eliminado ou mudou de nome. Verifica a tarefa.",
  hook_after_owed:
    "O script depois de uma cópia anterior ainda não terminou bem. Vê o que se passa com ele no computador. O computador volta a tentar por si.",
  paused:
    "O computador esteve em pausa demasiado tempo e a cópia não podia esperar tanto. É feita sozinha depois da pausa.",
  quota:
    "O limite de espaço deste computador foi atingido, por isso não começa nenhuma cópia nova. Aumenta-o na página do computador ou apaga cópias antigas.",
  quota_reached:
    "A cópia ultrapassou o limite de espaço deste computador e por isso foi terminada. Aumenta-o na página do computador ou apaga cópias antigas.",
  stalled:
    "O computador estava acessível, mas não enviou dados durante horas, por isso a cópia foi terminada. Se uma nova tentativa não ajudar, reinicia o computador.",
  update_unsigned:
    "Não está provado que a versão nova venha do fabricante, por isso não foi instalada. Coloca no servidor os ficheiros originais de uma versão publicada.",
  update_failed:
    "Não foi possível obter ou colocar a versão nova. O computador continua com a antiga. Tenta outra vez.",
  update_taken_back:
    "A versão nova não arrancou ou não chegou ao servidor, por isso a antiga voltou. As cópias continuam como antes.",
  "detail.said": "Mensagem: {detail}",
  "detail.code": "Código de saída: {detail}",
  "detail.drive": "Agora é: {detail}",
  "detail.count": "Afetados: {detail}",
  "detail.file": "Ficheiro: {detail}",
  "detail.folder": "Pasta: {detail}",
  "detail.script": "Script: {detail}",

  // Whole disks
  disk_missing: "O disco não está lá ou não se distingue de outro. Liga-o e tenta de novo.",
  disk_in_use:
    "O disco está a ser usado. Desmonta-o, fecha os programas que o usam e tenta de novo.",
  disk_system:
    "O sistema corre a partir deste disco, por isso não foi escrito. Só a pen de arranque o pode fazer.",
  disk_no_rights:
    "O programa no computador não tem permissão para aceder ao disco. Volta a instalá-lo lá como serviço.",
  disk_locked: "Uma unidade do disco está bloqueada com BitLocker. Desbloqueia-a e tenta de novo.",
  disk_partition_table: "A tabela de partições do disco está danificada e não se consegue ler.",
  disk_unsupported: "Este tipo de disco não é suportado.",
  disk_too_small:
    "O disco é mais pequeno do que o da cópia. Usa um que seja pelo menos do mesmo tamanho.",
  disk_sector:
    "O disco é construído de outra forma do que o da cópia, os seus setores têm outro tamanho. Usa outro. O mesmo acontece quando a cópia não indica o tamanho dos setores.",
  disk_changed:
    "Entretanto o disco foi alterado ou usado. Fecha os programas que o usam e tenta de novo.",
  disk_replaced:
    "O disco tem uma tabela de partições diferente da anterior. Confirma que é o certo.",
  disk_volume_live:
    "Esta unidade foi lida enquanto estava a ser usada. Os ficheiros abertos nessa altura podem estar incompletos.",
  "detail.volume": "Unidade: {detail}",
};
