/** This is "YapYap Dev", next to the released app. See tauri.dev.conf.json. */
export const devBuild: boolean =
  typeof import.meta.env !== "undefined" && import.meta.env.MODE === "dev-build";
