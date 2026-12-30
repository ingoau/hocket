import { bridge } from "../core/bridge";

let loading: Promise<typeof import("errata-sdk")> | undefined;

export function loadErrata() {
  loading ??= Promise.all([import("errata-sdk"), bridge().meta()]).then(([sdk, meta]) => {
    sdk.configure({ version: meta.version, commit: import.meta.env.HOCKET_COMMIT || undefined });
    return sdk;
  }).catch((error: unknown) => {
    loading = undefined;
    throw error;
  });
  return loading;
}

export function logFile(name: string, at: number, text: string, used: Set<string>): File {
  const stem = name.toLowerCase().replace(/[^a-z0-9]+/g, "-").slice(0, 60).replace(/^-|-$/g, "") || "device";
  let file = `${stem}.log`;
  for (let i = 2; used.has(file); i++) file = `${stem}-${i}.log`;
  used.add(file);
  return new File([`Source: ${name}\nIncident: ${new Date(at).toISOString()}\n\n`, text], file, { type: "text/plain" });
}
