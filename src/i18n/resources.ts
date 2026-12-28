import commonEn from "../locales/en/common.json";
import appEn from "../locales/en/app.json";
import recordEn from "../locales/en/record.json";
import followsEn from "../locales/en/follows.json";
import libraryEn from "../locales/en/library.json";
import editorEn from "../locales/en/editor.json";
import editorDialogsEn from "../locales/en/editorDialogs.json";
import settingsEn from "../locales/en/settings.json";
import pluginsEn from "../locales/en/plugins.json";
import watchEn from "../locales/en/watch.json";

import commonZh from "../locales/zh-CN/common.json";
import appZh from "../locales/zh-CN/app.json";
import recordZh from "../locales/zh-CN/record.json";
import followsZh from "../locales/zh-CN/follows.json";
import libraryZh from "../locales/zh-CN/library.json";
import editorZh from "../locales/zh-CN/editor.json";
import editorDialogsZh from "../locales/zh-CN/editorDialogs.json";
import settingsZh from "../locales/zh-CN/settings.json";
import pluginsZh from "../locales/zh-CN/plugins.json";
import watchZh from "../locales/zh-CN/watch.json";

/**
 * i18next resources are bundled synchronously so the first render already has
 * translations and never needs to suspend on a language load.
 *
 * English is the source locale and the fallback for every unsupported language.
 */
export const resources = {
  en: {
    common: commonEn,
    app: appEn,
    record: recordEn,
    follows: followsEn,
    library: libraryEn,
    editor: editorEn,
    editorDialogs: editorDialogsEn,
    settings: settingsEn,
    plugins: pluginsEn,
    watch: watchEn,
  },
  "zh-CN": {
    common: commonZh,
    app: appZh,
    record: recordZh,
    follows: followsZh,
    library: libraryZh,
    editor: editorZh,
    editorDialogs: editorDialogsZh,
    settings: settingsZh,
    plugins: pluginsZh,
    watch: watchZh,
  },
} as const;

/** Typed namespace map used by the `i18next` module augmentation. */
export type AppResources = {
  common: typeof commonEn;
  app: typeof appEn;
  record: typeof recordEn;
  follows: typeof followsEn;
  library: typeof libraryEn;
  editor: typeof editorEn;
  editorDialogs: typeof editorDialogsEn;
  settings: typeof settingsEn;
  plugins: typeof pluginsEn;
  watch: typeof watchEn;
};

export const defaultNS = "common";
