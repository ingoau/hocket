// What logging out loses, in words for its confirmation (Settings → Account → Log out).
import type { SignOutPreview } from "@core/api";
import { t } from "@shared/strings";
import { fmtBytes } from "./format";

/**
 * The account's data goes; so do its downloads (how many, how big) and any changes not yet sent.
 * Without a preview (the query failed) it can't say what is there, so it warns about both.
 */
export function logOutMessage(preview: SignOutPreview | undefined): string {
  const parts = [t("settings.logOutBody")];
  if (!preview) {
    parts.push(t("settings.logOutUnknown"));
    return parts.join(" ");
  }
  const size = fmtBytes(preview.downloadedBytes);
  if (preview.downloadedTracks > 0) parts.push(t(preview.downloadedTracks === 1 ? "settings.logOutDownload" : "settings.logOutDownloads", { count: preview.downloadedTracks, size }));
  // Files on disk the count missed (a partly downloaded pin): still deleted.
  else if (preview.downloadedBytes > 0) parts.push(t("settings.logOutDownloadsSize", { size }));
  if (preview.unsentChanges > 0) parts.push(t(preview.unsentChanges === 1 ? "settings.logOutUnsentOne" : "settings.logOutUnsent", { count: preview.unsentChanges }));
  return parts.join(" ");
}
