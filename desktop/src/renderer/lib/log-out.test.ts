import { describe, expect, it } from "vitest";
import { logOutMessage } from "./log-out";

describe("logOutMessage", () => {
  it("says only that the account's data goes when nothing else would be lost", () => {
    const m = logOutMessage({ unsentChanges: 0, downloadedTracks: 0, downloadedBytes: 0 });
    expect(m).toContain("starts setup again");
    expect(m).not.toContain("downloaded");
    expect(m).not.toContain("reached the server");
  });

  it("names the downloads (count and size) and the unsent changes", () => {
    const m = logOutMessage({ unsentChanges: 3, downloadedTracks: 12, downloadedBytes: 5 * 1024 * 1024 });
    expect(m).toContain("12 downloaded songs (5");
    expect(m).toContain("MB) will be deleted");
    expect(m).toContain("3 changes haven't reached the server yet and will be lost.");
  });

  it("uses the singular for one of each", () => {
    const m = logOutMessage({ unsentChanges: 1, downloadedTracks: 1, downloadedBytes: 2048 });
    expect(m).toContain("1 downloaded song (");
    expect(m).toContain("1 change hasn't reached the server");
  });

  it("without a preview (the query failed) still confirms, warning about downloads and unsent changes", () => {
    const m = logOutMessage(undefined);
    expect(m).toContain("starts setup again");
    expect(m).toContain("any downloaded songs will be deleted");
    expect(m).toContain("haven't reached the server yet will be lost");
  });

  it("names downloads by their size when there are bytes on disk but no counted songs", () => {
    const m = logOutMessage({ unsentChanges: 0, downloadedTracks: 0, downloadedBytes: 3 * 1024 * 1024 });
    expect(m).toContain("Downloaded songs (3");
    expect(m).toContain("MB) will be deleted.");
  });
});
