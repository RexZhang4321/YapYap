// Builds and serves both platforms' windows for as long as the tests run.
import { serveBuilt } from "../ui-fixture.mjs";

export default async function serve() {
  const servers = await Promise.all([
    serveBuilt(1424, "windows"),
    serveBuilt(1425, "macos"),
    serveBuilt(1426, "windows", "dev-build"),
  ]);
  return () => Promise.all(servers.map((server) => server.close()));
}
