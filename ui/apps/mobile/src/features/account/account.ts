import * as Crypto from "expo-crypto";
import Constants from "expo-constants";
import * as Device from "expo-device";
import * as SecureStore from "expo-secure-store";
import * as WebBrowser from "expo-web-browser";
import * as Encoding from "effect/encoding/Base64Url";
import * as Schema from "effect/Schema";
import * as Atom from "effect/reactivity/Atom";
import { useAtomValue } from "@effect/atom-react";
import { getMessages, msg } from "gt-react-native";
import { AppState } from "react-native";

import { uuidv4 } from "../../lib/uuid";
import { appAtomRegistry } from "../../state/atom-registry";

const AccountDevice = Schema.Struct({
  id: Schema.String,
  environmentId: Schema.String,
  name: Schema.String,
  os: Schema.String,
  online: Schema.Boolean,
  /** Where others open it, while it lets them. */
  url: Schema.optional(Schema.NullOr(Schema.String)),
});
export type AccountDevice = typeof AccountDevice.Type;

const Listing = Schema.Struct({
  email: Schema.String,
  own: Schema.String,
  devices: Schema.Array(AccountDevice),
});

const Saved = Schema.Struct({
  /** Tells the account that it is the same phone when it signs in again. */
  phone: Schema.String,
  /** The account server as typed, or as it was last used. */
  server: Schema.optional(Schema.String),
  token: Schema.optional(Schema.String),
  email: Schema.optional(Schema.String),
  /** Environments this phone got through the account. */
  added: Schema.Array(Schema.String),
  /** Environments the user took out of this phone, which stay out until added again. */
  removed: Schema.Array(Schema.String),
});
type Saved = typeof Saved.Type;

const decodeSaved = Schema.decodeUnknownSync(Schema.fromJsonString(Saved));
const decodeListing = Schema.decodeUnknownSync(Listing);
const decodeToken = Schema.decodeUnknownSync(Schema.Struct({ token: Schema.String }));
const decodeWay = Schema.decodeUnknownSync(
  Schema.Struct({ url: Schema.String, code: Schema.String, approval: Schema.Boolean }),
);

const STORE_KEY = "zerux.account";
const REQUEST_TIMEOUT_MS = 15_000;
const REFRESH_MS = 15_000;

/** The account server this build comes with, if any. */
const builtInServer = String(Constants.expoConfig?.extra?.connectUrl ?? "").trim();
/** Whether the user has to type an address first. */
export const asksServer = builtInServer === "";

export interface Account {
  readonly isLoaded: boolean;
  readonly isSignedIn: boolean;
  readonly server: string;
  readonly email: string | null;
  /** This phone's own id in the account. */
  readonly own: string | null;
  /** Null until the account server has answered. */
  readonly devices: ReadonlyArray<AccountDevice> | null;
  /** Why the list may be an old one. */
  readonly problem: string | null;
}

export const accountAtom = Atom.make<Account>({
  isLoaded: false,
  isSignedIn: false,
  server: builtInServer,
  email: null,
  own: null,
  devices: null,
  problem: null,
}).pipe(Atom.keepAlive, Atom.withLabel("mobile:account"));

export const useAccount = () => useAtomValue(accountAtom);

/** What the account remembers about the environments of this phone. */
export const accountRecordAtom = Atom.make<Pick<Saved, "added" | "removed">>({
  added: [],
  removed: [],
}).pipe(Atom.keepAlive, Atom.withLabel("mobile:account-record"));

let saved: Saved | null = null;

const show = (change: Partial<Account>) =>
  appAtomRegistry.update(accountAtom, (account) => ({ ...account, ...change }));

function save(change: Partial<Saved>): void {
  if (saved === null) return;
  saved = { ...saved, ...change };
  // The keychain writes at once, so a token is kept before anything uses it.
  SecureStore.setItem(STORE_KEY, JSON.stringify(saved), {
    keychainAccessible: SecureStore.AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY,
  });
  if (change.added || change.removed) {
    appAtomRegistry.set(accountRecordAtom, { added: saved.added, removed: saved.removed });
  }
}

const without = (ids: ReadonlyArray<string>, id: string) => ids.filter((one) => one !== id);

export function recordAdded(environmentId: string): void {
  if (saved === null) return;
  save({
    added: [...without(saved.added, environmentId), environmentId],
    removed: without(saved.removed, environmentId),
  });
}

/** Keeps a computer the user took out of this phone from coming back by itself. */
export function recordRemoved(environmentId: string): void {
  if (!saved?.added.includes(environmentId)) return;
  save({
    added: without(saved.added, environmentId),
    removed: [...without(saved.removed, environmentId), environmentId],
  });
}

export function forgetAdded(environmentIds: ReadonlyArray<string>): void {
  if (saved === null) return;
  save({ added: saved.added.filter((id) => !environmentIds.includes(id)) });
}

/** Shows an answer the account server gave in its own words. */
export class AccountError extends Error {}
class SignedOutError extends Error {}

/** The address of an account server: https, or http on this very device for development. */
export function accountServerUrl(typed: string): URL | null {
  const text = typed.trim();
  if (text === "") return null;
  try {
    const url = new URL(text.includes("://") ? text : `https://${text}`);
    const local = url.hostname === "localhost" || url.hostname === "127.0.0.1";
    if (url.protocol !== "https:" && !(url.protocol === "http:" && local)) return null;
    return new URL("/", url);
  } catch {
    return null;
  }
}

async function call(
  base: URL,
  path: string,
  options: { readonly token?: string; readonly post?: unknown } = {},
): Promise<unknown> {
  const m = await getMessages();
  const abort = new AbortController();
  const timer = setTimeout(() => abort.abort(), REQUEST_TIMEOUT_MS);
  try {
    let response: Response;
    let text: string;
    try {
      response = await fetch(new URL(`/api/${path}`, base).toString(), {
        method: options.post === undefined ? "GET" : "POST",
        headers: {
          ...(options.token ? { authorization: `Bearer ${options.token}` } : {}),
          ...(options.post === undefined ? {} : { "content-type": "application/json" }),
        },
        ...(options.post === undefined ? {} : { body: JSON.stringify(options.post) }),
        signal: abort.signal,
      });
      text = await response.text();
    } catch {
      throw new AccountError(
        m(msg("The account server does not answer. Check its address and the network.")),
      );
    }
    if (response.status === 401 && options.token) throw new SignedOutError();
    let answer: unknown = {};
    try {
      if (text !== "") answer = JSON.parse(text);
    } catch {
      answer = null;
    }
    if (response.ok && answer !== null) return answer;
    const said = (answer as { readonly error?: unknown } | null)?.error;
    throw new AccountError(
      typeof said === "string" ? said : m(msg("The account server gave an unexpected answer.")),
    );
  } finally {
    clearTimeout(timer);
  }
}

async function ask(path: string, post?: unknown): Promise<unknown> {
  const m = await getMessages();
  const base = accountServerUrl(saved?.server ?? "");
  const token = saved?.token;
  if (!base || !token) throw new AccountError(m(msg("This phone is not signed in.")));
  try {
    return await call(base, path, { token, ...(post === undefined ? {} : { post }) });
  } catch (error) {
    if (!(error instanceof SignedOutError)) throw error;
    const problem = m(msg("This phone was signed out of the account. Sign in again to use it."));
    if (saved?.token === token) forget(problem);
    throw new AccountError(problem);
  }
}

function forget(problem: string | null): void {
  if (saved !== null) {
    const { token: _token, email: _email, ...rest } = saved;
    saved = rest;
    save({});
  }
  show({ isSignedIn: false, email: null, own: null, devices: null, problem });
}

const random = () => Encoding.encode(Crypto.getRandomBytes(32));

/** False when the user turned back. */
export async function signIn(server: string): Promise<boolean> {
  const m = await getMessages();
  await load();
  const base = accountServerUrl(asksServer ? server : builtInServer);
  if (!base) {
    throw new AccountError(
      m(msg("Enter the address of your account server, like connect.example.com.")),
    );
  }
  const verifier = random();
  const mark = random();
  const challenge = Encoding.encode(
    new Uint8Array(
      await Crypto.digest(Crypto.CryptoDigestAlgorithm.SHA256, new TextEncoder().encode(verifier)),
    ),
  );
  const page = new URL("/signin", base);
  page.searchParams.set("challenge", challenge);
  page.searchParams.set("state", mark);
  // Google refuses a page inside an app; this is the browser's own.
  const back = await WebBrowser.openAuthSessionAsync(page.toString(), "zerux://account");
  if (back.type !== "success") return false;
  const said = new URL(back.url).searchParams;
  if (said.get("state") !== mark) {
    throw new AccountError(m(msg("This sign-in is no longer valid. Try again.")));
  }
  const code = said.get("code");
  if (!code) {
    if (said.get("error") === "cancelled") return false;
    throw new AccountError(
      said.get("error") === "not_allowed"
        ? m(msg("This Google account may not use that account server."))
        : m(msg("Google did not confirm the account. Try again.")),
    );
  }
  const { token } = decodeToken(
    await call(base, "token", {
      post: {
        code,
        verifier,
        environmentId: saved!.phone,
        name: Device.deviceName ?? Device.modelName ?? "iPhone",
        os: `iOS ${Device.osVersion ?? ""}`.trim(),
      },
    }),
  );
  const address = base.host;
  save({ token, server: base.protocol === "https:" ? address : base.origin });
  show({ isSignedIn: true, server: saved!.server!, devices: null, problem: null });
  await refreshAccount();
  return true;
}

export async function signOut(): Promise<void> {
  // Without an answer it is signed out here all the same; a computer can remove it there.
  await ask("signout", {}).catch(() => undefined);
  forget(null);
}

let refreshing: Promise<void> | null = null;

export function refreshAccount(): Promise<void> {
  refreshing ??= (async () => {
    const token = saved?.token;
    if (!token) return;
    try {
      const listing = decodeListing(await ask("computers"));
      // Signed out while it was on its way.
      if (saved?.token !== token) return;
      if (saved.email !== listing.email) save({ email: listing.email });
      show({ ...listing, problem: null });
    } catch (error) {
      if (saved?.token === token) {
        show({ problem: error instanceof Error ? error.message : String(error) });
      }
    }
  })().finally(() => {
    refreshing = null;
  });
  return refreshing;
}

/** The way into a computer of the account, good for one use. */
export const wayInto = async (device: AccountDevice) =>
  decodeWay(await ask(`computers/${encodeURIComponent(device.id)}/connect`, {}));

let loading: Promise<void> | null = null;

function load(): Promise<void> {
  loading ??= (async () => {
    let text: string | null = null;
    try {
      text = await SecureStore.getItemAsync(STORE_KEY);
    } catch (error) {
      // A locked keychain is read again on the next try, and never written over.
      loading = null;
      throw error;
    }
    try {
      saved = text === null ? null : decodeSaved(text);
    } catch {
      saved = null;
    }
    if (saved === null) {
      saved = { phone: uuidv4(), added: [], removed: [] };
      save({});
    }
    appAtomRegistry.set(accountRecordAtom, { added: saved.added, removed: saved.removed });
    show({
      isLoaded: true,
      isSignedIn: saved.token !== undefined,
      server: asksServer ? (saved.server ?? "") : builtInServer,
      email: saved.email ?? null,
    });
  })();
  return loading;
}

/** Reads the saved sign-in, and asks for the computers while the app is in front. */
export function installAccount(): () => void {
  const refresh = () => {
    if (AppState.currentState !== "active") return;
    void load().then(refreshAccount, () => undefined);
  };
  void load().then(refresh, () => undefined);
  const timer = setInterval(refresh, REFRESH_MS);
  const subscription = AppState.addEventListener("change", (state) => {
    if (state === "active") refresh();
  });
  return () => {
    clearInterval(timer);
    subscription.remove();
  };
}
