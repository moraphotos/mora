import { FormEvent, ReactNode, useEffect, useState } from "react";
import { api } from "../api";

function Shell({ title, subtitle, children }: { title: string; subtitle: string; children: ReactNode }) {
  return (
    <div className="flex min-h-screen items-center justify-center bg-[#FDFBF8] px-5 text-[#171826]">
      <div className="w-full max-w-[360px]">
        <img src="/mora-icon.svg" alt="Mora" className="h-11 w-11 rounded-2xl shadow-sm" />
        <h1 className="mt-6 text-[22px] font-semibold tracking-tight">{title}</h1>
        <p className="mt-1 text-[13px] leading-relaxed text-neutral-500">{subtitle}</p>
        <div className="mt-7">{children}</div>
        <p className="mt-10 text-[11px] text-neutral-400">Mora Photos · your family library, on your own disks.</p>
      </div>
    </div>
  );
}

function Field(props: React.InputHTMLAttributes<HTMLInputElement> & { label: string }) {
  const { label, ...rest } = props;
  return (
    <label className="block">
      <span className="text-[11px] font-medium text-neutral-500">{label}</span>
      <input
        {...rest}
        className="mt-1 w-full rounded-xl border border-black/10 bg-white px-3.5 py-2.5 text-sm outline-none transition focus:border-[#4E60EC] focus:ring-4 focus:ring-[#4E60EC]/10"
      />
    </label>
  );
}

function useSubmit(fn: () => Promise<unknown>, onDone: () => void) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await fn();
      onDone();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }
  return { error, busy, submit };
}

function Submit({ busy, children }: { busy: boolean; children: ReactNode }) {
  return (
    <button
      disabled={busy}
      className="mt-2 w-full rounded-xl bg-[#171826] py-2.5 text-sm font-medium text-white transition hover:bg-neutral-800 disabled:opacity-50"
    >
      {busy ? "…" : children}
    </button>
  );
}

const Err = ({ error }: { error: string | null }) => (error ? <p className="text-xs text-red-600">{error}</p> : null);

export function SetupScreen({ onDone }: { onDone: () => void }) {
  const [username, setUsername] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [password, setPassword] = useState("");
  const { error, busy, submit } = useSubmit(
    () => api("/auth/setup", { body: { username, display_name: displayName || username, password } }),
    onDone
  );
  return (
    <Shell title="Welcome to Mora Photos" subtitle="Create the owner account for this household library. You can invite family members afterwards.">
      <form onSubmit={submit} className="space-y-3">
        <Field label="Username" value={username} onChange={(e) => setUsername(e.target.value)} autoFocus required autoComplete="username" />
        <Field label="Display name" value={displayName} onChange={(e) => setDisplayName(e.target.value)} placeholder={username || "Lucas"} />
        <Field label="Password (8+ characters)" type="password" minLength={8} value={password} onChange={(e) => setPassword(e.target.value)} required autoComplete="new-password" />
        <Err error={error} />
        <Submit busy={busy}>Create owner account</Submit>
      </form>
    </Shell>
  );
}

export function LoginScreen({ onDone }: { onDone: () => void }) {
  const [login, setLogin] = useState("");
  const [password, setPassword] = useState("");
  const { error, busy, submit } = useSubmit(() => api("/auth/login", { body: { login, password } }), onDone);
  return (
    <Shell title="Sign in" subtitle="Your household photo library.">
      <form onSubmit={submit} className="space-y-3">
        <Field label="Username or email" value={login} onChange={(e) => setLogin(e.target.value)} autoFocus required autoComplete="username" />
        <Field label="Password" type="password" value={password} onChange={(e) => setPassword(e.target.value)} required autoComplete="current-password" />
        <Err error={error} />
        <Submit busy={busy}>Sign in</Submit>
      </form>
    </Shell>
  );
}

export function InviteScreen({ token, onDone }: { token: string; onDone: () => void }) {
  const [invite, setInvite] = useState<{ role: string; display_hint: string | null; expires_at: string } | null>(null);
  const [invalid, setInvalid] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");

  useEffect(() => {
    api<{ role: string; display_hint: string | null; expires_at: string }>(`/auth/invite/${token}`)
      .then((inv) => {
        setInvite(inv);
        if (inv.display_hint) setName(inv.display_hint);
      })
      .catch((e) => setInvalid(e.message));
  }, [token]);

  const { error, busy, submit } = useSubmit(
    () => api("/auth/accept-invite", { body: { token, display_name: name, password, email: email || undefined } }),
    () => {
      window.history.replaceState(null, "", "/");
      onDone();
    }
  );

  if (invalid) {
    return (
      <Shell title="Invite unavailable" subtitle={`This invite link is no longer valid (${invalid}). Ask a family member for a new one.`}>
        <a href="/" className="text-sm font-medium text-[#4E60EC]">
          Go to sign in →
        </a>
      </Shell>
    );
  }

  return (
    <Shell
      title="You're invited"
      subtitle={
        invite
          ? `Join this family's Mora library as ${invite.role.replace("_", "-")}. Link valid until ${new Date(invite.expires_at).toLocaleDateString()}.`
          : "Checking your invite…"
      }
    >
      {invite && (
        <form onSubmit={submit} className="space-y-3">
          <Field label="Your name" value={name} onChange={(e) => setName(e.target.value)} autoFocus required />
          <Field label="Email (optional)" type="email" value={email} onChange={(e) => setEmail(e.target.value)} autoComplete="email" />
          <Field label="Password (8+ characters)" type="password" minLength={8} value={password} onChange={(e) => setPassword(e.target.value)} required autoComplete="new-password" />
          <Err error={error} />
          <Submit busy={busy}>Join the library</Submit>
        </form>
      )}
    </Shell>
  );
}
