// What logging out loses, in words for its confirmation (Settings → Accounts → Log out).
import type { SignOutPreview } from "@core/api";
import { t } from "@shared/strings";
import { fmtBytes } from "./format";

/** The account's data goes; so do its downloads (how many, how big) and any changes not yet sent. */
export function logOutMessage(preview: SignOutPreview | undefined): string {
  const parts = [t("settings.logOutBody")];
  if (preview && preview.downloadedTracks > 0) {
    const size = fmtBytes(preview.downloadedBytes);
    parts.push(t(preview.downloadedTracks === 1 ? "settings.logOutDownload" : "settings.logOutDownloads", { count: preview.downloadedTracks, size }));
  }
  if (preview && preview.unsentChanges > 0) parts.push(t(preview.unsentChanges === 1 ? "settings.logOutUnsentOne" : "settings.logOutUnsent", { count: preview.unsentChanges }));
  return parts.join(" ");
}
