// One-time Google Drive authorization for AulaLite class recordings.
//
// Usage (run it yourself on a machine with a browser):
//   node ops/google-drive/get-drive-token.mjs <path-to-.env> <client_secret_….json>
//   node ops/google-drive/get-drive-token.mjs <path-to-.env> <oauth-client-id> <oauth-client-secret>
//
// Before running it, in Google Cloud Console (one project):
//   1. APIs & Services > Library: enable "Google Drive API".
//   2. OAuth consent screen: set it up, then set Publishing status to
//      "In production". drive.file is a non-sensitive scope, so no review is
//      needed; while the app stays in "Testing", Google expires the refresh
//      token after 7 days and recordings stop uploading.
//   3. Credentials > Create credentials > OAuth client ID > "Desktop app", then
//      download its JSON (the first form above keeps the secret off the
//      command line).
//
// It runs Google's loopback + PKCE consent flow with the least-privilege scope
// drive.file: AulaLite can only see the files it creates (it makes its own
// "AulaLite Recordings" folder). GOOGLE_DRIVE_CLIENT_ID / _CLIENT_SECRET /
// _REFRESH_TOKEN are written into the given .env (a timestamped backup is
// kept); secrets are never printed. Restart the backend afterwards so it reads
// them; its log then says "class recordings upload to Google Drive".
import http from "node:http";
import crypto from "node:crypto";
import fs from "node:fs";
import { exec } from "node:child_process";

const [envPath, clientArg, secretArg] = process.argv.slice(2);
const usage = () => {
  console.error("usage: node get-drive-token.mjs <path-to-.env> <client_secret_….json>");
  console.error("   or: node get-drive-token.mjs <path-to-.env> <oauth-client-id> <oauth-client-secret>");
  process.exit(2);
};
if (!envPath || !clientArg) usage();
if (!fs.existsSync(envPath)) { console.error(`no such file: ${envPath}`); process.exit(2); }

let clientId = clientArg;
let clientSecret = secretArg;
if (!secretArg) {
  // A downloaded OAuth client JSON: {"installed": {"client_id", "client_secret", …}}.
  if (!fs.existsSync(clientArg)) usage();
  const json = JSON.parse(fs.readFileSync(clientArg, "utf8"));
  const client = json.installed || json.web;
  if (!client || !client.client_id || !client.client_secret) {
    console.error(`${clientArg} is not an OAuth client JSON (expected an "installed" Desktop app client)`);
    process.exit(2);
  }
  clientId = client.client_id;
  clientSecret = client.client_secret;
}

const b64url = (buf) => buf.toString("base64").replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const verifier = b64url(crypto.randomBytes(48));
const challenge = b64url(crypto.createHash("sha256").update(verifier).digest());
const state = b64url(crypto.randomBytes(16));

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url, "http://127.0.0.1");
  if (url.pathname !== "/") { res.writeHead(404); return res.end(); }
  const done = (msg) => { res.writeHead(200, { "content-type": "text/plain; charset=utf-8" }); res.end(msg); };
  if (url.searchParams.get("state") !== state) return done("State mismatch; start again.");
  if (url.searchParams.get("error")) {
    done(`Google said: ${url.searchParams.get("error")}`);
    console.error(`consent failed: ${url.searchParams.get("error")}`);
    return server.close();
  }
  const code = url.searchParams.get("code");
  const redirectUri = `http://127.0.0.1:${server.address().port}/`;
  const tokenResp = await fetch("https://oauth2.googleapis.com/token", {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ code, client_id: clientId, client_secret: clientSecret, redirect_uri: redirectUri,
                                grant_type: "authorization_code", code_verifier: verifier }),
  });
  const tokens = await tokenResp.json();
  if (!tokenResp.ok || !tokens.refresh_token) {
    done("Token exchange failed; see the terminal.");
    console.error(`token exchange failed: ${tokenResp.status} ${tokens.error || ""} ${tokens.error_description || ""}`);
    console.error("If no refresh_token came back, remove the app's access at https://myaccount.google.com/permissions and run this again.");
    return server.close();
  }
  const values = { GOOGLE_DRIVE_CLIENT_ID: clientId, GOOGLE_DRIVE_CLIENT_SECRET: clientSecret, GOOGLE_DRIVE_REFRESH_TOKEN: tokens.refresh_token };
  const original = fs.readFileSync(envPath, "utf8");
  const backup = `${envPath}.bak.drive-${new Date().toISOString().replace(/[:.]/g, "-")}`;
  fs.writeFileSync(backup, original);
  let text = original;
  for (const [k, v] of Object.entries(values)) {
    const line = `${k}=${v}`;
    const re = new RegExp(`^${k}=.*$`, "m");
    text = re.test(text) ? text.replace(re, line) : `${text.replace(/\s*$/, "\n")}${line}\n`;
  }
  fs.writeFileSync(envPath, text);
  done("AulaLite can now save class recordings to your Google Drive. You can close this tab.");
  console.log(`Saved GOOGLE_DRIVE_CLIENT_ID, GOOGLE_DRIVE_CLIENT_SECRET and GOOGLE_DRIVE_REFRESH_TOKEN to ${envPath}`);
  console.log(`Backup of the previous file: ${backup}`);
  console.log(`Granted scope: ${tokens.scope}`);
  console.log("Now restart the backend so it picks them up.");
  server.close();
});

server.listen(0, "127.0.0.1", () => {
  const redirectUri = `http://127.0.0.1:${server.address().port}/`;
  const auth = new URL("https://accounts.google.com/o/oauth2/v2/auth");
  auth.search = new URLSearchParams({
    client_id: clientId, redirect_uri: redirectUri, response_type: "code",
    scope: "https://www.googleapis.com/auth/drive.file", access_type: "offline", prompt: "consent",
    state, code_challenge: challenge, code_challenge_method: "S256",
  }).toString();
  console.log("Opening Google sign-in. Sign in with the Google account whose Drive should hold the recordings.");
  console.log(`If the browser does not open, visit:\n${auth}`);
  const target = auth.toString();
  if (process.platform === "win32") exec(`start "" "${target.replace(/&/g, "^&")}"`, { shell: "cmd.exe" });
  else exec(`${process.platform === "darwin" ? "open" : "xdg-open"} '${target}'`);
});
