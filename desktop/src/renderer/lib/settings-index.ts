// Settings search: every setting row a person might look for, as data, with
// the section it lives in. Labels and descriptions come from the same strings
// the rows show, so the index reads the way the page does; keywords add the
// words people search with that the labels don't use ("dark mode", "bass").
// Each id is the row's anchor on its page (`setting-<id>`), which the Settings
// view scrolls to and highlights when a result is picked.
import { t, type StringId } from "@shared/strings";

export const SETTINGS_SECTIONS = ["general", "audio", "transcoding", "connect", "storage", "lyrics", "appearance", "customisation", "gestures", "shortcuts", "backup", "diagnostics", "advanced", "about"] as const;
export type SettingsSection = (typeof SETTINGS_SECTIONS)[number];

export interface SettingEntry {
  id: string;
  section: SettingsSection;
  label: StringId;
  desc?: StringId;
  keywords?: StringId;
}

export const SETTINGS_INDEX: SettingEntry[] = [
  { id: "servers", section: "general", label: "settings.servers", keywords: "settingsSearch.kw.servers" },
  { id: "shares", section: "general", label: "settings.shares", desc: "settings.sharesDesc", keywords: "settingsSearch.kw.shares" },
  // No description: it names the coordinator, which would then turn up for "coordinator".
  { id: "offlineMode", section: "general", label: "settings.offlineMode", keywords: "settingsSearch.kw.offlineMode" },
  { id: "syncInterval", section: "general", label: "settings.syncInterval", desc: "settings.syncIntervalDesc", keywords: "settingsSearch.kw.syncInterval" },
  { id: "fullReconcile", section: "general", label: "settings.fullReconcile", desc: "settings.fullReconcileDesc", keywords: "settingsSearch.kw.fullReconcile" },
  { id: "searchServer", section: "general", label: "settings.searchServer", desc: "settings.searchServerDesc", keywords: "settingsSearch.kw.searchServer" },
  { id: "playlistFolders", section: "general", label: "settings.playlistFolders", desc: "settings.playlistFoldersDesc", keywords: "settingsSearch.kw.playlistFolders" },
  { id: "closeToTray", section: "general", label: "settings.closeToTray", keywords: "settingsSearch.kw.closeToTray" },
  { id: "settingsSync", section: "general", label: "settings.settingsSync", keywords: "settingsSearch.kw.settingsSync" },
  { id: "savedQueueCap", section: "general", label: "settingsSearch.savedQueueCap", keywords: "settingsSearch.kw.savedQueueCap" },
  { id: "ratingBridge", section: "general", label: "settings.ratingBridge", keywords: "settingsSearch.kw.ratingBridge" },
  { id: "queueSection", section: "general", label: "settings.queueSection", desc: "settings.queueSectionDesc", keywords: "settingsSearch.kw.queueSection" },
  { id: "resumeAlbums", section: "general", label: "settings.resumeAlbums", desc: "settings.resumeAlbumsDesc", keywords: "settingsSearch.kw.resumeAlbums" },
  { id: "replayGain", section: "audio", label: "settings.replayGain", keywords: "settingsSearch.kw.replayGain" },
  { id: "replayGainPreamp", section: "audio", label: "settingsSearch.replayGainPreamp", keywords: "settingsSearch.kw.replayGain" },
  { id: "normalisation", section: "audio", label: "settings.normalisation", keywords: "settingsSearch.kw.normalisation" },
  { id: "gapless", section: "audio", label: "settings.gapless", keywords: "settingsSearch.kw.gapless" },
  { id: "transitions", section: "audio", label: "settings.transitions", keywords: "settingsSearch.kw.transitions" },
  { id: "outputDevice", section: "audio", label: "settings.outputDevice", keywords: "settingsSearch.kw.outputDevice" },
  { id: "exclusive", section: "audio", label: "settings.exclusive", keywords: "settingsSearch.kw.exclusive" },
  { id: "eq", section: "audio", label: "settings.eq", keywords: "settingsSearch.kw.eq" },
  { id: "transcodingFormat", section: "transcoding", label: "settingsSearch.transcodingFormat", keywords: "settingsSearch.kw.transcoding" },
  { id: "transcodingBitrate", section: "transcoding", label: "settingsSearch.transcodingBitrate", keywords: "settingsSearch.kw.transcoding" },
  { id: "transcodingCannotDecode", section: "transcoding", label: "settings.transcodingCannotDecode", keywords: "settingsSearch.kw.transcoding" },
  { id: "deviceName", section: "connect", label: "settings.deviceName", keywords: "settingsSearch.kw.deviceName" },
  { id: "coordinator", section: "connect", label: "coordinator.title", keywords: "settingsSearch.kw.coordinator" },
  { id: "lanDiscovery", section: "connect", label: "settings.lanDiscovery", keywords: "settingsSearch.kw.lanDiscovery" },
  { id: "headphoneHandoff", section: "connect", label: "settings.headphoneHandoff", desc: "settings.headphoneHandoffDesc", keywords: "settingsSearch.kw.headphoneHandoff" },
  { id: "storageUsage", section: "storage", label: "settings.storageUsage", keywords: "settingsSearch.kw.storage" },
  { id: "cacheUsage", section: "storage", label: "settings.cacheUsage", keywords: "settingsSearch.kw.cache" },
  { id: "cacheBudget", section: "storage", label: "settings.cacheBudget", desc: "settings.cacheBudgetDesc", keywords: "settingsSearch.kw.cache" },
  { id: "dataSaved", section: "storage", label: "settings.dataSaved", keywords: "settingsSearch.kw.dataSaved" },
  { id: "storageWarn", section: "storage", label: "settings.storageWarn", keywords: "settingsSearch.kw.storage" },
  { id: "clearCache", section: "storage", label: "downloads.clearCache", keywords: "settingsSearch.kw.cache" },
  { id: "clearLyricsCache", section: "storage", label: "settings.clearLyricsCache", desc: "settings.clearLyricsCacheDesc", keywords: "settingsSearch.kw.lyricsCache" },
  { id: "batterySaver", section: "storage", label: "settings.batterySaver", desc: "settings.batterySaverNow", keywords: "settingsSearch.kw.batterySaver" },
  { id: "batterySaverAuto", section: "storage", label: "settings.batterySaverAuto", keywords: "settingsSearch.kw.batterySaver" },
  { id: "batterySaverAutoLevel", section: "storage", label: "settings.batterySaverAutoLevel", keywords: "settingsSearch.kw.batterySaver" },
  { id: "externalLyrics", section: "lyrics", label: "settings.externalLyrics", desc: "settings.externalLyricsPrivacy", keywords: "settingsSearch.kw.externalLyrics" },
  { id: "lyricsFps", section: "lyrics", label: "settings.lyricsFps", keywords: "settingsSearch.kw.lyricsFps" },
  { id: "lyricsFpsBattery", section: "lyrics", label: "settings.lyricsFpsBattery", keywords: "settingsSearch.kw.lyricsFps" },
  { id: "theme", section: "appearance", label: "settings.theme", keywords: "settingsSearch.kw.theme" },
  { id: "accent", section: "appearance", label: "settings.accent", keywords: "settingsSearch.kw.accent" },
  { id: "dynamicAccent", section: "appearance", label: "settings.dynamicAccent", keywords: "settingsSearch.kw.dynamicAccent" },
  { id: "animatedBackground", section: "appearance", label: "settings.animatedBackground", keywords: "settingsSearch.kw.animatedBackground" },
  { id: "immersiveArtwork", section: "appearance", label: "settings.immersiveArtwork", keywords: "settingsSearch.kw.immersiveArtwork" },
  { id: "playerRating", section: "appearance", label: "settings.playerRating", keywords: "settingsSearch.kw.playerRating" },
  { id: "albumTrackArtists", section: "appearance", label: "settings.albumTrackArtists", desc: "settings.albumTrackArtistsDesc", keywords: "settingsSearch.kw.albumTrackArtists" },
  { id: "fullscreenIdleHide", section: "appearance", label: "settings.fullscreenIdleHide", desc: "settings.fullscreenIdleHideDesc" },
  { id: "lyricsSize", section: "appearance", label: "settings.lyricsSize", desc: "settings.lyricsSizeDesc" },
  { id: "lyricsAnimated", section: "appearance", label: "settings.lyricsAnimated", desc: "settings.lyricsAnimatedDesc", keywords: "settingsSearch.kw.animatedBackground" },
  { id: "sidebarItems", section: "customisation", label: "settings.sidebarItems", keywords: "settingsSearch.kw.customise" },
  { id: "contextMenuItems", section: "customisation", label: "settings.contextMenuItems", keywords: "settingsSearch.kw.customise" },
  { id: "mediaSessionButtons", section: "customisation", label: "settings.mediaSessionButtons", keywords: "settingsSearch.kw.customise" },
  { id: "gesturesEnabled", section: "gestures", label: "settings.gestures.enabled", desc: "settings.gestures.enabledDesc", keywords: "settingsSearch.kw.gestures" },
  { id: "gestureRows", section: "gestures", label: "settings.gestures.rows", desc: "settings.gestures.rowsDesc", keywords: "settingsSearch.kw.gestures" },
  { id: "gestureQueue", section: "gestures", label: "settings.gestures.queue", desc: "settings.gestures.queueDesc", keywords: "settingsSearch.kw.gestures" },
  { id: "gestureCover", section: "gestures", label: "settings.gestures.cover", desc: "settings.gestures.coverDesc", keywords: "settingsSearch.kw.gestures" },
  { id: "gesturePage", section: "gestures", label: "settings.gestures.page", desc: "settings.gestures.pageDesc", keywords: "settingsSearch.kw.gestures" },
  { id: "swipeListRight", section: "gestures", label: "settings.gestures.listRight", keywords: "settingsSearch.kw.gestures" },
  { id: "swipeListLeft", section: "gestures", label: "settings.gestures.listLeft", keywords: "settingsSearch.kw.gestures" },
  { id: "swipeQueueRight", section: "gestures", label: "settings.gestures.queueRight", keywords: "settingsSearch.kw.gestures" },
  { id: "swipeQueueLeft", section: "gestures", label: "settings.gestures.queueLeft", keywords: "settingsSearch.kw.gestures" },
  { id: "gestureStash", section: "gestures", label: "settings.gestures.stash", desc: "settings.gestures.stashDesc", keywords: "settingsSearch.kw.gestures" },
  { id: "swipeStashRight", section: "gestures", label: "settings.gestures.stashRight", keywords: "settingsSearch.kw.gestures" },
  { id: "swipeStashLeft", section: "gestures", label: "settings.gestures.stashLeft", keywords: "settingsSearch.kw.gestures" },
  { id: "swipeDirection", section: "gestures", label: "settings.gestures.direction", desc: "settings.gestures.directionDesc", keywords: "settingsSearch.kw.gestures" },
  { id: "swipeSensitivity", section: "gestures", label: "settings.gestures.sensitivity", desc: "settings.gestures.sensitivityDesc", keywords: "settingsSearch.kw.gestures" },
  { id: "swipeHaptics", section: "gestures", label: "settings.gestures.haptics", desc: "settings.gestures.hapticsDesc", keywords: "settingsSearch.kw.gestures" },
  { id: "exportConfig", section: "backup", label: "settings.exportConfig", keywords: "settingsSearch.kw.backup" },
  { id: "importConfig", section: "backup", label: "settings.importConfig", keywords: "settingsSearch.kw.backup" },
  { id: "copyDiagnostics", section: "diagnostics", label: "settings.copyDiagnostics", keywords: "settingsSearch.kw.diagnostics" },
  { id: "paletteTelemetry", section: "diagnostics", label: "settings.paletteTelemetry", desc: "settings.paletteTelemetryDesc", keywords: "settingsSearch.kw.paletteTelemetry" },
  { id: "refreshServer", section: "advanced", label: "settings.refreshServer", desc: "settings.refreshServerDesc", keywords: "settingsSearch.kw.refreshServer" },
  { id: "developerMode", section: "advanced", label: "settings.developerMode", keywords: "settingsSearch.kw.developer" },
  { id: "developerOpen", section: "advanced", label: "settings.developerOpen", desc: "settings.developerOpenDesc", keywords: "settingsSearch.kw.developer" },
];

/** Keywords for a whole section, so "keys" finds Keyboard shortcuts and "logs" finds Diagnostics. */
const SECTION_KEYWORDS: Partial<Record<SettingsSection, StringId>> = {
  customisation: "settingsSearch.kw.customise",
  gestures: "settingsSearch.kw.gestures",
  shortcuts: "settingsSearch.kw.shortcuts",
  backup: "settingsSearch.kw.backup",
  diagnostics: "settingsSearch.kw.diagnostics",
  advanced: "settingsSearch.kw.developer",
  about: "settingsSearch.kw.about",
};

export function sectionLabel(section: SettingsSection): string {
  return t(`settings.section.${section}` as StringId);
}

export type SettingsHit =
  | { kind: "section"; section: SettingsSection; label: string }
  | { kind: "setting"; id: string; section: SettingsSection; label: string };

/** Lower case without accents, so "equaliser" and "Égaliseur" compare plainly. */
function fold(s: string): string {
  return s.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase();
}

/**
 * Every word of the query must appear in the entry (its label, description,
 * keywords or section name). A label that starts with the query ranks first,
 * then a label that contains every word, then the rest; sections come before
 * the settings in them at the same rank. Empty for a blank query.
 */
export function searchSettings(query: string): SettingsHit[] {
  const words = fold(query).split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  const q = words.join(" ");
  const scored: { hit: SettingsHit; score: number; order: number }[] = [];
  const consider = (hit: SettingsHit, haystack: string, order: number) => {
    const label = fold(hit.label);
    const all = `${label} ${fold(haystack)}`;
    if (!words.every((w) => all.includes(w))) return;
    const score = label.startsWith(q) ? 0 : words.every((w) => label.includes(w)) ? 1 : 2;
    scored.push({ hit, score, order });
  };
  SETTINGS_SECTIONS.forEach((section, i) => {
    const kw = SECTION_KEYWORDS[section];
    consider({ kind: "section", section, label: sectionLabel(section) }, kw ? t(kw) : "", i * 100);
  });
  SETTINGS_INDEX.forEach((e, i) => {
    const haystack = [e.desc ? t(e.desc) : "", e.keywords ? t(e.keywords) : "", sectionLabel(e.section)].join(" ");
    consider({ kind: "setting", id: e.id, section: e.section, label: t(e.label) }, haystack, SETTINGS_SECTIONS.indexOf(e.section) * 100 + 1 + i);
  });
  return scored.sort((a, b) => a.score - b.score || a.order - b.order).map((s) => s.hit);
}
