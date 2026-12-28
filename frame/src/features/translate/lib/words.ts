import { languageName } from "$shared/lib/language-name";
import * as m from "$shared/i18n/messages";
import { getLocale } from "$shared/i18n/runtime";
import type { TranslateReasonView } from "$shared/ipc/bindings";
import { languages } from "$shared/lib/locale.svelte";

const SERVICES: Readonly<Record<string, string>> = {
  google: "Google",
  deepl: "DeepL",
  libre: "LibreTranslate",
  ollama: "Ollama",
};

/** Native names none while it does not know which is chosen. */
export const serviceName = (id: string) => SERVICES[id] ?? m.translate_service_title();

/** A language in the interface's own words. */
export const named = (tag: string) => languageName(tag, getLocale());

/** Every language a text can be put into, each in its own words. */
export const targets = () =>
  languages()
    .map((tag) => ({ tag, name: languageName(tag, tag) }))
    .sort((a, b) => a.name.localeCompare(b.name));

export function reasonText(reason: TranslateReasonView, id: string, target: string): string {
  const service = serviceName(id);
  switch (reason) {
    case "offline":
      return m.translate_failed_offline({ service });
    case "timed_out":
      return m.translate_failed_timed_out({ service });
    case "busy":
      return m.translate_failed_busy({ service });
    case "quota":
      return m.translate_failed_quota({ service });
    case "bad_key":
      return m.translate_failed_key({ service });
    case "bad_address":
      return m.translate_failed_address({ service });
    case "unsupported":
      return m.translate_failed_unsupported({ service });
    case "service":
      return m.translate_failed_service({ service });
    case "page":
      return m.translate_failed_page();
    case "nothing":
      return m.translate_failed_nothing();
    case "same":
      return m.translate_failed_same({ language: named(target) });
    case "long":
      return m.translate_failed_long();
  }
}
