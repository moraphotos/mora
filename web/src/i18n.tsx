import { createContext, ReactNode, useCallback, useContext, useEffect, useState } from "react";

export type Lang = "zh" | "en";

const STORAGE_KEY = "mora.lang";

function detectBrowserLang(): Lang {
  if (typeof navigator === "undefined") return "en";
  const langs = navigator.languages?.length ? navigator.languages : [navigator.language];
  for (const l of langs) {
    if (!l) continue;
    if (/^zh/i.test(l)) return "zh";
    if (/^en/i.test(l)) return "en";
  }
  return "en";
}

function readLang(): Lang {
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (stored === "zh" || stored === "en") return stored;
  } catch {
    // ignore
  }
  return detectBrowserLang();
}

interface I18nContextValue {
  lang: Lang;
  locale: string;
  setLang: (lang: Lang) => void;
  toggleLang: () => void;
  /** Pick Chinese or English copy reactively based on active language. */
  tr: (zh: string, en: string) => string;
}

const I18nContext = createContext<I18nContextValue>({
  lang: "en",
  locale: "en-US",
  setLang: () => {},
  toggleLang: () => {},
  tr: (_zh, en) => en,
});

export function I18nProvider({ children }: { children: ReactNode }) {
  const [lang, setLangState] = useState<Lang>(readLang);

  useEffect(() => {
    document.documentElement.lang = lang === "zh" ? "zh-CN" : "en";
    document.title = lang === "zh" ? "Mora Photos — 家庭共享图库与胶片暗房" : "Mora Photos — Family Photo Library & Optical Darkroom";
  }, [lang]);

  const setLang = useCallback((next: Lang) => {
    setLangState(next);
    try {
      localStorage.setItem(STORAGE_KEY, next);
    } catch {
      // ignore
    }
  }, []);

  const toggleLang = useCallback(() => {
    setLangState((cur) => {
      const next: Lang = cur === "zh" ? "en" : "zh";
      try {
        localStorage.setItem(STORAGE_KEY, next);
      } catch {
        // ignore
      }
      return next;
    });
  }, []);

  const tr = useCallback((zh: string, en: string) => (lang === "zh" ? zh : en), [lang]);
  const locale = lang === "zh" ? "zh-CN" : "en-US";

  return <I18nContext.Provider value={{ lang, locale, setLang, toggleLang, tr }}>{children}</I18nContext.Provider>;
}

export function useI18n() {
  return useContext(I18nContext);
}
