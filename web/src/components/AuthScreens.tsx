import { FormEvent, ReactNode, useEffect, useState } from "react";
import { Languages, Loader2, Monitor, Moon, Sun } from "lucide-react";
import { api } from "../api";
import { useI18n } from "../i18n";
import { useTheme } from "../theme";

/* ------------------------------------------------------------------ theme + language dock (shared with the app shell) */

/** Two compact buttons: theme (System → Light → Dark) and language (中文 ⇄ EN). */
export function ThemeLangDock({ className = "", stretch = false }: { className?: string; stretch?: boolean }) {
  const { pref, cyclePref } = useTheme();
  const { lang, toggleLang, tr } = useI18n();
  const ThemeIcon = pref === "light" ? Sun : pref === "dark" ? Moon : Monitor;
  const themeLabel = pref === "light" ? tr("浅色", "Light") : pref === "dark" ? tr("深色", "Dark") : tr("跟随系统", "System");
  const btn = `inline-flex items-center justify-center gap-1.5 rounded-lg border border-hairline bg-surface px-2.5 py-1.5 text-[11.5px] font-medium text-ink-2 transition hover:bg-hover hover:text-ink ${
    stretch ? "flex-1" : ""
  }`;
  return (
    <div className={`flex items-center gap-1.5 ${className}`}>
      <button onClick={cyclePref} className={btn} title={tr(`外观：${themeLabel}（点击切换）`, `Appearance: ${themeLabel} (click to switch)`)}>
        <ThemeIcon className="h-3.5 w-3.5" />
        {themeLabel}
      </button>
      <button onClick={toggleLang} className={btn} title={lang === "zh" ? "Switch to English" : "切换到中文"}>
        <Languages className="h-3.5 w-3.5" />
        {lang === "zh" ? "中文" : "EN"}
      </button>
    </div>
  );
}

/* ------------------------------------------------------------------ auth screens */

function Shell({ title, subtitle, children }: { title: string; subtitle?: string; children: ReactNode }) {
  return (
    <div className="relative flex min-h-screen items-center justify-center bg-canvas px-5 py-16 text-ink">
      <ThemeLangDock className="absolute right-4 top-4" />
      <div className="w-full max-w-[360px]">
        <img src="/mora-icon.svg" alt="Mora" className="h-11 w-11 rounded-2xl shadow-sm" />
        <h1 className="mt-6 text-[22px] font-semibold tracking-tight">{title}</h1>
        {subtitle && <p className="mt-1 text-[13px] leading-relaxed text-ink-2">{subtitle}</p>}
        <div className="mt-7">{children}</div>
      </div>
    </div>
  );
}

function Field(props: React.InputHTMLAttributes<HTMLInputElement> & { label: string }) {
  const { label, ...rest } = props;
  return (
    <label className="block">
      <span className="text-xs font-medium text-ink-2">{label}</span>
      <input
        {...rest}
        className="mt-1 w-full rounded-lg border border-hairline-strong bg-surface px-3.5 py-2.5 text-sm text-ink outline-none transition placeholder:text-ink-3 focus:border-accent focus:ring-4 focus:ring-accent-soft"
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

function Submit({ busy, busyLabel, children }: { busy: boolean; busyLabel?: string; children: ReactNode }) {
  return (
    <button
      disabled={busy}
      className="mt-2 inline-flex w-full items-center justify-center gap-2 rounded-lg bg-ink py-2.5 text-sm font-medium text-canvas transition hover:opacity-90 active:scale-[0.98] disabled:opacity-50"
    >
      {busy && <Loader2 className="h-4 w-4 animate-spin" />}
      {busy ? busyLabel ?? children : children}
    </button>
  );
}

const Err = ({ error }: { error: string | null }) => (error ? <p className="text-xs text-danger">{error}</p> : null);

export function SetupScreen({ onDone }: { onDone: () => void }) {
  const { tr } = useI18n();
  const [username, setUsername] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [password, setPassword] = useState("");
  const { error, busy, submit } = useSubmit(
    () => api("/auth/setup", { body: { username, display_name: displayName || username, password } }),
    onDone
  );
  return (
    <Shell
      title={tr("欢迎使用 Mora Photos", "Welcome to Mora Photos")}
      subtitle={tr("创建管理员账号以开始使用，之后可以随时邀请家人加入。", "Create the owner account to get started. You can invite family members afterwards.")}
    >
      <form onSubmit={submit} className="space-y-3">
        <Field label={tr("用户名", "Username")} value={username} onChange={(e) => setUsername(e.target.value)} autoFocus required autoComplete="username" />
        <Field
          label={tr("显示名称", "Display name")}
          value={displayName}
          onChange={(e) => setDisplayName(e.target.value)}
          placeholder={username || tr("例如：小陈", "Your name")}
        />
        <Field
          label={tr("密码（至少 8 位）", "Password (8+ characters)")}
          type="password"
          minLength={8}
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          required
          autoComplete="new-password"
        />
        <Err error={error} />
        <Submit busy={busy} busyLabel={tr("正在创建…", "Creating…")}>
          {tr("创建管理员账号", "Create owner account")}
        </Submit>
      </form>
    </Shell>
  );
}

export function LoginScreen({ onDone }: { onDone: () => void }) {
  const { tr } = useI18n();
  const [login, setLogin] = useState("");
  const [password, setPassword] = useState("");
  const { error, busy, submit } = useSubmit(() => api("/auth/login", { body: { login, password } }), onDone);
  return (
    <Shell title={tr("登录 Mora Photos", "Sign in to Mora Photos")}>
      <form onSubmit={submit} className="space-y-3">
        <Field label={tr("用户名或邮箱", "Username or email")} value={login} onChange={(e) => setLogin(e.target.value)} autoFocus required autoComplete="username" />
        <Field label={tr("密码", "Password")} type="password" value={password} onChange={(e) => setPassword(e.target.value)} required autoComplete="current-password" />
        <Err error={error} />
        <Submit busy={busy} busyLabel={tr("正在登录…", "Signing in…")}>
          {tr("登录", "Sign in")}
        </Submit>
      </form>
    </Shell>
  );
}

export function InviteScreen({ token, onDone }: { token: string; onDone: () => void }) {
  const { tr, locale } = useI18n();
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
      <Shell
        title={tr("邀请已失效", "Invite unavailable")}
        subtitle={tr(`这个邀请链接已经不能用了（${invalid}），请让家人重新发一个。`, `This invite link is no longer valid (${invalid}). Ask a family member for a new one.`)}
      >
        <a href="/" className="text-sm font-medium text-accent">
          {tr("去登录 →", "Go to sign in →")}
        </a>
      </Shell>
    );
  }

  const roleLabels: Record<string, [string, string]> = {
    owner: ["管理员", "Owner"],
    co_admin: ["共同管理员", "Co-admin"],
    editor: ["家庭成员", "Editor"],
    member: ["家庭成员", "Member"],
    viewer: ["只读成员", "Viewer"],
  };
  const rolePair = invite?.role ? roleLabels[invite.role] : undefined;
  const role = rolePair ? tr(rolePair[0], rolePair[1]) : invite?.role ?? "";
  const until = invite ? new Date(invite.expires_at).toLocaleDateString(locale) : "";
  return (
    <Shell
      title={tr("收到家庭图库邀请", "You're invited")}
      subtitle={
        invite
          ? tr(`将以“${role}”身份加入图库，邀请有效期至 ${until}。`, `Join this library as ${role}. Link valid until ${until}.`)
          : tr("正在核对邀请…", "Checking your invite…")
      }
    >
      {!invite ? (
        <div className="space-y-3" aria-hidden>
          <div className="h-14 animate-pulse rounded-lg bg-surface-2" />
          <div className="h-14 animate-pulse rounded-lg bg-surface-2" />
          <div className="h-14 animate-pulse rounded-lg bg-surface-2" />
        </div>
      ) : (
        <form onSubmit={submit} className="space-y-3">
          <Field label={tr("你的名字", "Your name")} value={name} onChange={(e) => setName(e.target.value)} autoFocus required />
          <Field label={tr("邮箱（可选）", "Email (optional)")} type="email" value={email} onChange={(e) => setEmail(e.target.value)} autoComplete="email" />
          <Field
            label={tr("密码（至少 8 位）", "Password (8+ characters)")}
            type="password"
            minLength={8}
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            required
            autoComplete="new-password"
          />
          <Err error={error} />
          <Submit busy={busy} busyLabel={tr("正在加入…", "Joining…")}>
            {tr("加入图库", "Join the library")}
          </Submit>
        </form>
      )}
    </Shell>
  );
}
