// Every text of the interface, in the 12 languages of the Hangar family. German uses "du".

export const LANGUAGES = [
  "de",
  "en",
  "el",
  "es",
  "fr",
  "it",
  "ja",
  "pl",
  "pt",
  "ru",
  "tr",
  "zh",
] as const;
export type Language = (typeof LANGUAGES)[number];

const en = {
  "server.checking": "Looking for the server …",
  "server.up": "The server is running. Version {version}",
  "server.down": "The server does not answer.",
};
export type MessageKey = keyof typeof en;

const MESSAGES: Record<Language, Record<MessageKey, string>> = {
  de: {
    "server.checking": "Server wird gesucht …",
    "server.up": "Der Server läuft. Version {version}",
    "server.down": "Der Server antwortet nicht.",
  },
  en,
  el: {
    "server.checking": "Αναζήτηση διακομιστή …",
    "server.up": "Ο διακομιστής λειτουργεί. Έκδοση {version}",
    "server.down": "Ο διακομιστής δεν απαντά.",
  },
  es: {
    "server.checking": "Buscando el servidor …",
    "server.up": "El servidor está en marcha. Versión {version}",
    "server.down": "El servidor no responde.",
  },
  fr: {
    "server.checking": "Recherche du serveur …",
    "server.up": "Le serveur fonctionne. Version {version}",
    "server.down": "Le serveur ne répond pas.",
  },
  it: {
    "server.checking": "Ricerca del server …",
    "server.up": "Il server è in funzione. Versione {version}",
    "server.down": "Il server non risponde.",
  },
  ja: {
    "server.checking": "サーバーを探しています …",
    "server.up": "サーバーは稼働中です。バージョン {version}",
    "server.down": "サーバーが応答しません。",
  },
  pl: {
    "server.checking": "Szukanie serwera …",
    "server.up": "Serwer działa. Wersja {version}",
    "server.down": "Serwer nie odpowiada.",
  },
  pt: {
    "server.checking": "À procura do servidor …",
    "server.up": "O servidor está a funcionar. Versão {version}",
    "server.down": "O servidor não responde.",
  },
  ru: {
    "server.checking": "Поиск сервера …",
    "server.up": "Сервер работает. Версия {version}",
    "server.down": "Сервер не отвечает.",
  },
  tr: {
    "server.checking": "Sunucu aranıyor …",
    "server.up": "Sunucu çalışıyor. Sürüm {version}",
    "server.down": "Sunucu yanıt vermiyor.",
  },
  zh: {
    "server.checking": "正在查找服务器 …",
    "server.up": "服务器正在运行。版本 {version}",
    "server.down": "服务器没有响应。",
  },
};

/** The first of the browser's languages the interface speaks, otherwise English. */
export function pickLanguage(preferred: readonly string[]): Language {
  for (const tag of preferred) {
    const base = tag.toLowerCase().split("-")[0];
    const found = LANGUAGES.find((language) => language === base);
    if (found) return found;
  }
  return "en";
}

export function translate(
  language: Language,
  key: MessageKey,
  values: Readonly<Record<string, string>> = {},
): string {
  return MESSAGES[language][key].replace(
    /\{(\w+)\}/g,
    (whole, name: string) => values[name] ?? whole,
  );
}
