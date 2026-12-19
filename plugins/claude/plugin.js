(function () {
  const DEFAULT_CLAUDE_HOME = "~/.claude"
  const CRED_FILE_NAME = ".credentials.json"
  const KEYCHAIN_SERVICE_PREFIX = "Claude Code"
  const PROD_BASE_API_URL = "https://api.anthropic.com"
  const PROD_REFRESH_URL = "https://platform.claude.com/v1/oauth/token"
  const ADMIN_COST_REPORT_URL = "https://api.anthropic.com/v1/organizations/cost_report"
  const ADMIN_MESSAGES_USAGE_URL = "https://api.anthropic.com/v1/organizations/usage_report/messages"
  const ANTHROPIC_VERSION = "2023-06-01"
  const ADMIN_DAILY_BUCKETS = 31
  const ADMIN_MAX_PAGES = 100
  const PROD_CLIENT_ID = "9d1c250a-e61b-44d9-88ed-5944d1962f5e"
  const NON_PROD_CLIENT_ID = "22422756-60c9-4084-8eb7-27705fd5cf9a"
  const SCOPES =
    "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload"
  const REFRESH_BUFFER_MS = 5 * 60 * 1000 // refresh 5 minutes before expiration
  const CLAUDE_WEB_BASE_URL = "https://claude.ai/api"

  // Rate-limit state persisted across probe() calls (module scope survives re-invocations).
  const MIN_USAGE_FETCH_INTERVAL_MS = 5 * 60 * 1000  // never poll more than once per 5 min
  const DEFAULT_RATE_LIMIT_BACKOFF_MS = 5 * 60 * 1000 // fallback when no Retry-After header
  const RESET_GRANTS_CHECK_INTERVAL_MS = 60 * 60 * 1000
  const LIVE_USAGE_CACHE_FILE = "live-usage-cache.json"
  const LIVE_USAGE_CACHE_VERSION = 2
  const LIVE_USAGE_CACHE_MAX_AGE_MS = 24 * 60 * 60 * 1000
  const FALLBACK_CLAUDE_CODE_VERSION = "2.1.0"
  const CLAUDE_VERSION_CACHE_MS = 24 * 60 * 60 * 1000
  let rateLimitedUntilMs = 0  // epoch ms; 0 = not rate-limited
  let lastUsageFetchMs = 0    // epoch ms of the most-recent OAuth API attempt
  let cachedUsageData = null  // last successful OAuth API response body (parsed JSON)
  let lastWebUsageFetchMs = 0   // epoch ms of the most-recent Web API attempt
  let cachedWebUsageData = null // last successful Web API response body (parsed JSON)
  let activeCacheIdentity = null

  function bindUsageCache(ctx, creds, sessionKey) {
    const identity = ctx.host.crypto.sha256(JSON.stringify([
      creds && creds.oauth && creds.oauth.accessToken || "", sessionKey || "",
      ctx.provider && ctx.provider.workspaceId || "",
    ]))
    if (activeCacheIdentity !== identity) _resetState()
    activeCacheIdentity = identity
    ctx.claudeCacheIdentity = identity
    useAccount(ctx, null)
  }

  // Says whose limit a reading shows, so a hub can match it across machines.
  // Account and organization IDs go straight into the host's hash and are never kept.
  function accountKey(ctx, account, organization) {
    const host = ctx.host.account
    if (!host || typeof account !== "string" || typeof organization !== "string") return null
    return host.key([account, organization]) || null
  }

  function useAccount(ctx, key) {
    if (ctx.host.account) ctx.host.account.use(key || null, ctx.claudeCacheIdentity)
  }

  function profileAccountKey(ctx, creds) {
    const host = ctx.host.claude
    if (!creds || creds.source !== "file" || !hasProfileScope(creds) || !host || typeof host.accountKey !== "function") return null
    return host.accountKey(ctx.host.crypto.sha256(creds.oauth.accessToken)) || null
  }

  function utf8DecodeBytes(bytes) {
    // Prefer native TextDecoder when available (QuickJS may not expose it).
    if (typeof TextDecoder !== "undefined") {
      try {
        return new TextDecoder("utf-8", { fatal: false }).decode(new Uint8Array(bytes))
      } catch {}
    }

    // Minimal UTF-8 decoder (replacement char on invalid sequences).
    let out = ""
    for (let i = 0; i < bytes.length; ) {
      const b0 = bytes[i] & 0xff
      if (b0 < 0x80) {
        out += String.fromCharCode(b0)
        i += 1
        continue
      }

      // 2-byte
      if (b0 >= 0xc2 && b0 <= 0xdf) {
        if (i + 1 >= bytes.length) {
          out += "�"
          break
        }
        const b1 = bytes[i + 1] & 0xff
        if ((b1 & 0xc0) !== 0x80) {
          out += "�"
          i += 1
          continue
        }
        const cp = ((b0 & 0x1f) << 6) | (b1 & 0x3f)
        out += String.fromCharCode(cp)
        i += 2
        continue
      }

      // 3-byte
      if (b0 >= 0xe0 && b0 <= 0xef) {
        if (i + 2 >= bytes.length) {
          out += "�"
          break
        }
        const b1 = bytes[i + 1] & 0xff
        const b2 = bytes[i + 2] & 0xff
        const validCont = (b1 & 0xc0) === 0x80 && (b2 & 0xc0) === 0x80
        const notOverlong = !(b0 === 0xe0 && b1 < 0xa0)
        const notSurrogate = !(b0 === 0xed && b1 >= 0xa0)
        if (!validCont || !notOverlong || !notSurrogate) {
          out += "�"
          i += 1
          continue
        }
        const cp = ((b0 & 0x0f) << 12) | ((b1 & 0x3f) << 6) | (b2 & 0x3f)
        out += String.fromCharCode(cp)
        i += 3
        continue
      }

      // 4-byte
      if (b0 >= 0xf0 && b0 <= 0xf4) {
        if (i + 3 >= bytes.length) {
          out += "�"
          break
        }
        const b1 = bytes[i + 1] & 0xff
        const b2 = bytes[i + 2] & 0xff
        const b3 = bytes[i + 3] & 0xff
        const validCont = (b1 & 0xc0) === 0x80 && (b2 & 0xc0) === 0x80 && (b3 & 0xc0) === 0x80
        const notOverlong = !(b0 === 0xf0 && b1 < 0x90)
        const notTooHigh = !(b0 === 0xf4 && b1 > 0x8f)
        if (!validCont || !notOverlong || !notTooHigh) {
          out += "�"
          i += 1
          continue
        }
        const cp =
          ((b0 & 0x07) << 18) | ((b1 & 0x3f) << 12) | ((b2 & 0x3f) << 6) | (b3 & 0x3f)
        const n = cp - 0x10000
        out += String.fromCharCode(0xd800 + ((n >> 10) & 0x3ff), 0xdc00 + (n & 0x3ff))
        i += 4
        continue
      }

      out += "�"
      i += 1
    }
    return out
  }

  function tryParseCredentialJSON(ctx, text) {
    if (!text) return null
    const parsed = ctx.util.tryParseJson(text)
    if (parsed) return parsed

    // Some macOS keychain items are returned by `security ... -w` as hex-encoded UTF-8 bytes.
    // Example prefix: "7b0a" ( "{\\n" ).
    // Support both plain hex and "0x..." forms.
    let hex = String(text).trim()
    if (hex.startsWith("0x") || hex.startsWith("0X")) hex = hex.slice(2)
    if (!hex || hex.length % 2 !== 0) return null
    if (!/^[0-9a-fA-F]+$/.test(hex)) return null
    try {
      const bytes = []
      for (let i = 0; i < hex.length; i += 2) {
        bytes.push(parseInt(hex.slice(i, i + 2), 16))
      }
      const decoded = utf8DecodeBytes(bytes)
      const decodedParsed = ctx.util.tryParseJson(decoded)
      if (decodedParsed) return decodedParsed
    } catch {}

    return null
  }

  function readEnvText(ctx, name) {
    try {
      const value = ctx.host.env.get(name)
      if (value === null || value === undefined) return null
      const text = name === "CLAUDE_CONFIG_DIR" ? String(value) : String(value).trim()
      return text || null
    } catch {
      return null
    }
  }

  function readEnvFlag(ctx, name) {
    const value = readEnvText(ctx, name)
    if (!value) return false
    const lower = value.toLowerCase()
    return lower !== "0" && lower !== "false" && lower !== "no" && lower !== "off"
  }

  function cleanText(value) {
    if (value === null || value === undefined) return null
    let text = String(value).trim()
    if (!text) return null
    if ((text.startsWith('"') && text.endsWith('"')) || (text.startsWith("'") && text.endsWith("'"))) {
      text = text.slice(1, -1).trim()
    }
    return text || null
  }

  function readClaudeAdminApiKey(ctx) {
    const configured = cleanText(ctx.provider && ctx.provider.apiKey)
    if (configured) return configured

    const envNames = ["ANTHROPIC_ADMIN_KEY", "ANTHROPIC_ADMIN_API_KEY"]
    for (let i = 0; i < envNames.length; i++) {
      const value = cleanText(readEnvText(ctx, envNames[i]))
      if (value) return value
    }
    return null
  }

  function liveUsageCachePath(ctx) {
    if (!ctx.app || typeof ctx.app.pluginDataDir !== "string" || !ctx.app.pluginDataDir.trim()) {
      return null
    }
    return ctx.app.pluginDataDir + "/" + LIVE_USAGE_CACHE_FILE
  }

  function readLiveUsageCache(ctx) {
    const path = liveUsageCachePath(ctx)
    if (!path || !ctx.host.fs.exists(path)) return null
    try {
      const parsed = ctx.util.tryParseJson(ctx.host.fs.readText(path))
      if (!parsed || typeof parsed !== "object" || parsed.accountHash !== ctx.claudeCacheIdentity) return null
      return parsed
    } catch {
      return null
    }
  }

  function writeLiveUsageCache(ctx, updates) {
    const path = liveUsageCachePath(ctx)
    if (!path) return
    try {
      const cache = readLiveUsageCache(ctx) || {}
      for (const key in updates) {
        cache[key] = updates[key]
      }
      cache.version = LIVE_USAGE_CACHE_VERSION
      cache.accountHash = ctx.claudeCacheIdentity
      cache.updatedAtMs = Date.now()
      ctx.host.fs.writeText(path, JSON.stringify(cache, null, 2))
    } catch (e) {
      ctx.host.log.warn("Claude live usage cache write failed: " + String(e))
    }
  }

  function cachedLiveUsageData(cache, nowMs) {
    if (!cache || !cache.usageData || typeof cache.usageData !== "object") return null
    const fetchedAtMs = Number(cache.usageFetchedAtMs)
    if (!Number.isFinite(fetchedAtMs) || fetchedAtMs <= 0) return null
    if (nowMs - fetchedAtMs > LIVE_USAGE_CACHE_MAX_AGE_MS) return null
    return cache.usageData
  }

  function getClaudeHomeOverride(ctx) {
    return readEnvText(ctx, "CLAUDE_CONFIG_DIR")
  }

  // Claude Code names its credential store from CLAUDE_SECURESTORAGE_CONFIG_DIR
  // when set (empty selects the default store), else from CLAUDE_CONFIG_DIR.
  // Returns the literal directory, or null for the default store.
  function getSecureStorageDir(ctx) {
    let secure = null
    try {
      secure = ctx.host.env.get("CLAUDE_SECURESTORAGE_CONFIG_DIR")
    } catch {
      secure = null
    }
    if (secure !== null && secure !== undefined) return String(secure) || null
    return readEnvText(ctx, "CLAUDE_CONFIG_DIR")
  }

  function getClaudeCredentialsPath(ctx) {
    return (getSecureStorageDir(ctx) || DEFAULT_CLAUDE_HOME) + "/" + CRED_FILE_NAME
  }

  function getOauthConfig(ctx) {
    let baseApiUrl = PROD_BASE_API_URL
    let refreshUrl = PROD_REFRESH_URL
    let clientId = PROD_CLIENT_ID
    let oauthFileSuffix = ""

    const isAntUser = readEnvText(ctx, "USER_TYPE") === "ant"
    if (isAntUser && readEnvFlag(ctx, "USE_LOCAL_OAUTH")) {
      const localApiBase = readEnvText(ctx, "CLAUDE_LOCAL_OAUTH_API_BASE")
      baseApiUrl = (localApiBase || "http://localhost:8000").replace(/\/+$/, "")
      refreshUrl = baseApiUrl + "/v1/oauth/token"
      clientId = NON_PROD_CLIENT_ID
      oauthFileSuffix = "-local-oauth"
    } else if (isAntUser && readEnvFlag(ctx, "USE_STAGING_OAUTH")) {
      baseApiUrl = "https://api-staging.anthropic.com"
      refreshUrl = "https://platform.staging.ant.dev/v1/oauth/token"
      clientId = NON_PROD_CLIENT_ID
      oauthFileSuffix = "-staging-oauth"
    }

    const customOauthBase = readEnvText(ctx, "CLAUDE_CODE_CUSTOM_OAUTH_URL")
    if (customOauthBase) {
      const base = customOauthBase.replace(/\/+$/, "")
      baseApiUrl = base
      refreshUrl = base + "/v1/oauth/token"
      oauthFileSuffix = "-custom-oauth"
    }

    const clientIdOverride = readEnvText(ctx, "CLAUDE_CODE_OAUTH_CLIENT_ID")
    if (clientIdOverride) {
      clientId = clientIdOverride
    }

    return {
      baseApiUrl: baseApiUrl,
      usageUrl: baseApiUrl + "/api/oauth/usage",
      refreshUrl: refreshUrl,
      clientId: clientId,
      oauthFileSuffix: oauthFileSuffix,
    }
  }

  function buildClaudeBaseKeychainService(ctx) {
    return KEYCHAIN_SERVICE_PREFIX + getOauthConfig(ctx).oauthFileSuffix + "-credentials"
  }

  function computeKeychainHashSuffix(ctx) {
    // Mirrors upstream Claude Code (decompiled from the binary):
    //   const dir = process.env.CLAUDE_SECURESTORAGE_CONFIG_DIR ?? process.env.CLAUDE_CONFIG_DIR
    //   const suffix = !dir ? "" : "-" + sha256(dir.normalize("NFC")).slice(0, 8)
    // The hash is ONLY appended for an explicit non-empty directory; otherwise
    // upstream uses the legacy unhashed service name.
    const explicitConfigDir = getSecureStorageDir(ctx)
    if (!explicitConfigDir) return null
    const sha256Hex = ctx.host && ctx.host.crypto && ctx.host.crypto.sha256Hex
    if (typeof sha256Hex !== "function") return null
    // Match upstream's `.normalize("NFC")` exactly.
    const normalized =
      typeof explicitConfigDir.normalize === "function"
        ? explicitConfigDir.normalize("NFC")
        : explicitConfigDir
    const digest = sha256Hex(normalized)
    if (typeof digest !== "string" || digest.length < 8) return null
    return digest.slice(0, 8)
  }

  function getClaudeKeychainServiceCandidates(ctx) {
    const base = buildClaudeBaseKeychainService(ctx)
    if (!getSecureStorageDir(ctx)) return [base]
    const hash = computeKeychainHashSuffix(ctx)
    if (!hash) throw {code: "failed", message: "The host cannot resolve this Claude profile's credential service."}
    return [base + "-" + hash]
  }

  function readKeychainCredentialText(ctx, service) {
    const keychain = ctx.host.keychain
    if (!keychain) return null
    const currentUser = typeof keychain.readGenericPasswordForCurrentUser === "function"
    const read = currentUser ? keychain.readGenericPasswordForCurrentUser : keychain.readGenericPassword
    if (typeof read !== "function") return null
    try {
      const value = read.call(keychain, service)
      return value ? {value, source: currentUser ? "keychain-current-user" : "keychain-legacy"} : null
    } catch (e) {
      // Missing auth can fall back to this profile's file. Denied/locked stores
      // must remain distinguishable, and never broaden the account lookup.
      if (/credential-(denied|unavailable|account-mismatch|malformed):/.test(String(e))) throw e
      return null
    }
  }

  function loadFileCredentials(ctx) {
    const credFile = getClaudeCredentialsPath(ctx)
    if (ctx.host.fs.exists(credFile)) {
      try {
        const text = ctx.host.fs.readText(credFile)
        const parsed = tryParseCredentialJSON(ctx, text)
        if (parsed) {
          const oauth = parsed.claudeAiOauth
          if (oauth && oauth.accessToken) {
            ctx.host.log.info("credentials loaded from file")
            return { oauth, source: "file", fullData: parsed }
          }
        }
        ctx.host.log.warn("credentials file exists but no valid oauth data")
      } catch (e) {
        ctx.host.log.warn("credentials file read failed: " + String(e))
      }
    }

    return null
  }

  function loadKeychainCredentials(ctx) {
    // Upstream uses Keychain on macOS and profile files on Linux/Windows.
    if (ctx.app.platform !== "macos") return null
    // An explicit profile reads only its own hashed service.
    for (const service of getClaudeKeychainServiceCandidates(ctx)) {
      const keychainResult = readKeychainCredentialText(ctx, service)
      if (keychainResult && keychainResult.value) {
        const parsed = tryParseCredentialJSON(ctx, keychainResult.value)
        if (parsed) {
          const oauth = parsed.claudeAiOauth
          if (oauth && oauth.accessToken) {
            ctx.host.log.info("credentials loaded from keychain (service=" + service + ")")
            return { oauth, source: keychainResult.source, serviceName: service, fullData: parsed }
          }
        }
        ctx.host.log.warn("keychain has data for " + service + " but no valid oauth")
        // Continue: a stale legacy entry shouldn't shadow a valid hashed one.
      }
    }

    return null
  }

  function loadStoredCredentials(ctx, suppressMissingWarn) {
    // Recent Claude Code versions keep the current session in Keychain and can
    // leave a stale credentials file behind, so Keychain wins when valid.
    let keychainError = null
    let keychainCredentials = null
    try { keychainCredentials = loadKeychainCredentials(ctx) } catch (e) { keychainError = e }
    if (keychainCredentials) return keychainCredentials

    const fileCredentials = loadFileCredentials(ctx)
    if (fileCredentials) return fileCredentials

    if (keychainError) throw keychainError

    if (!suppressMissingWarn) {
      ctx.host.log.warn("no credentials found")
    }
    return null
  }

  function loadCredentials(ctx) {
    const injected = readInjectedCredential(ctx)
    if (injected) return injected

    const envAccessToken = readEnvText(ctx, "CLAUDE_CODE_OAUTH_TOKEN")
    const stored = loadStoredCredentials(ctx, !!envAccessToken)
    // setup-token credentials cannot read quotas; prefer the signed-in profile.
    if (stored && stored.oauth && stored.oauth.accessToken && hasProfileScope(stored)) return stored
    if (!envAccessToken) {
      return stored
    }

    const oauth = stored && stored.oauth ? Object.assign({}, stored.oauth) : {}
    oauth.accessToken = envAccessToken
    return {
      oauth: oauth,
      source: stored ? stored.source : null,
      serviceName: stored ? stored.serviceName : null,
      fullData: stored ? stored.fullData : null,
      inferenceOnly: true,
    }
  }

  function readInjectedCredential(ctx) {
    try {
      if (!ctx.host.credentials || typeof ctx.host.credentials.get !== "function") return null
      const raw = ctx.host.credentials.get()
      if (!raw) return null
      const credential = ctx.util.tryParseJson(String(raw))
      if (!credential) return null
      const accessToken = String(credential.accessToken || credential.sessionKey || "").trim()
      const refreshToken = String(credential.refreshToken || "").trim()
      if (!accessToken && !refreshToken) return null
      return {
        oauth: {
          accessToken,
          refreshToken,
          expiresAt: typeof credential.expiresAt === "number" ? credential.expiresAt : null,
          scopes: ["user:profile"],
        },
        source: "provider-account",
        serviceName: null,
        fullData: { claudeAiOauth: {} },
      }
    } catch (e) {
      ctx.host.log.warn("provider account credential read failed: " + String(e))
      return null
    }
  }

  function hasProfileScope(creds) {
    if (!creds || creds.inferenceOnly) {
      return false
    }
    const scopes = creds.oauth && creds.oauth.scopes
    if (Array.isArray(scopes) && scopes.length > 0) {
      return scopes.indexOf("user:profile") !== -1
    }
    return true
  }

  function saveCredentials(ctx, source, serviceName, fullData) {
    if (source === "provider-account") {
      try {
        if (ctx.host.credentials && typeof ctx.host.credentials.update === "function") {
          const oauth = fullData && fullData.claudeAiOauth ? fullData.claudeAiOauth : {}
          ctx.host.credentials.update(JSON.stringify({
            accessToken: oauth.accessToken || null,
            refreshToken: oauth.refreshToken || null,
            expiresAt: oauth.expiresAt || null,
          }))
        }
      } catch (e) {
        ctx.host.log.error("Failed to update provider account credentials: " + String(e))
      }
      return
    }
    // MUST use minified JSON - macOS `security -w` hex-encodes values with newlines,
    // which Claude Code can't read back, causing it to invalidate the session.
    const text = JSON.stringify(fullData)
    if (source === "file") {
      try {
        ctx.host.fs.writeText(getClaudeCredentialsPath(ctx), text)
      } catch (e) {
        ctx.host.log.error("Failed to write Claude credentials file: " + String(e))
      }
      return
    }
    if (!serviceName) {
      ctx.host.log.error("Refusing keychain write: missing service name (source=" + source + ")")
      return
    }
    if (source === "keychain-current-user") {
      try {
        if (typeof ctx.host.keychain.writeGenericPasswordForCurrentUser === "function") {
          ctx.host.keychain.writeGenericPasswordForCurrentUser(serviceName, text)
        } else {
          ctx.host.keychain.writeGenericPassword(serviceName, text)
        }
      } catch (e) {
        ctx.host.log.error("Failed to write Claude credentials keychain: " + String(e))
      }
    } else if (source === "keychain-legacy" || source === "keychain") {
      try {
        ctx.host.keychain.writeGenericPassword(serviceName, text)
      } catch (e) {
        ctx.host.log.error("Failed to write Claude credentials keychain: " + String(e))
      }
    }
  }

  function needsRefresh(ctx, oauth, nowMs) {
    return ctx.util.needsRefreshByExpiry({
      nowMs,
      expiresAtMs: oauth.expiresAt,
      bufferMs: REFRESH_BUFFER_MS,
    })
  }

  function refreshToken(ctx, creds) {
    const { oauth, source, fullData } = creds
    if (!oauth.refreshToken) {
      ctx.host.log.warn("refresh skipped: no refresh token")
      return null
    }

    const oauthConfig = getOauthConfig(ctx)
    ctx.host.log.info("attempting token refresh")
    try {
      const resp = ctx.util.request({
        method: "POST",
        url: oauthConfig.refreshUrl,
        headers: { "Content-Type": "application/json" },
        bodyText: JSON.stringify({
          grant_type: "refresh_token",
          refresh_token: oauth.refreshToken,
          client_id: oauthConfig.clientId,
          scope: SCOPES,
        }),
        timeoutMs: 15000,
      })

      if (resp.status === 400 || resp.status === 401) {
        let errorCode = null
        const body = ctx.util.tryParseJson(resp.bodyText)
        if (body) errorCode = body.error || body.error_description
        ctx.host.log.error("refresh failed: status=" + resp.status + " error=" + String(errorCode))
        if (errorCode === "invalid_grant") {
          throw "Session expired. Run `claude` to log in again."
        }
        throw "Token expired. Run `claude` to log in again."
      }
      if (resp.status < 200 || resp.status >= 300) {
        ctx.host.log.warn("refresh returned unexpected status: " + resp.status)
        return null
      }

      const body = ctx.util.tryParseJson(resp.bodyText)
      if (!body) {
        ctx.host.log.warn("refresh response not valid JSON")
        return null
      }
      const newAccessToken = body.access_token
      if (!newAccessToken) {
        ctx.host.log.warn("refresh response missing access_token")
        return null
      }

      // Update oauth credentials
      oauth.accessToken = newAccessToken
      if (body.refresh_token) oauth.refreshToken = body.refresh_token
      if (typeof body.expires_in === "number") {
        oauth.expiresAt = Date.now() + body.expires_in * 1000
      }

      // Persist updated credentials back to the same source we read from.
      fullData.claudeAiOauth = oauth
      saveCredentials(ctx, source, creds.serviceName, fullData)
      const previous = readLiveUsageCache(ctx)
      bindUsageCache(ctx, creds, getSessionKey(ctx))
      // The new token is the same login, so it keeps the known account.
      if (previous && previous.accountKey) {
        writeLiveUsageCache(ctx, { accountKey: previous.accountKey })
        useAccount(ctx, previous.accountKey)
      }

      ctx.host.log.info("refresh succeeded, new token expires in " + (body.expires_in || "unknown") + "s")
      return newAccessToken
    } catch (e) {
      if (typeof e === "string") throw e
      ctx.host.log.error("refresh exception: " + String(e))
      return null
    }
  }

  function semverParts(text) {
    const match = typeof text === "string" && /^(\d+)\.(\d+)\.(\d+)$/.exec(text.trim())
    return match ? [Number(match[1]), Number(match[2]), Number(match[3])] : null
  }

  function newestVersion(names) {
    let best = null
    for (const name of names || []) {
      const parts = semverParts(name)
      const newer = parts && (!best || parts[0] - best[0] || parts[1] - best[1] || parts[2] - best[2]) > 0
      if (newer) best = parts
    }
    return best ? best.join(".") : null
  }

  // The installed Claude Code version from its install layout, without
  // launching it: the native installer's .../claude/versions/X.Y.Z, Homebrew's
  // .../claude-code/<version>/claude, or an npm package.json.
  function installedClaudeVersion(ctx) {
    const fs = ctx.host.fs
    const home = fs.homeDir
    const list = (dir) => {
      try { return fs.listDir(dir) || [] } catch { return [] }
    }
    for (const dir of [home + "/.local/share/claude/versions", "/opt/homebrew/Caskroom/claude-code", "/usr/local/Caskroom/claude-code"]) {
      const version = newestVersion(list(dir))
      if (version) return version
    }
    const packages = [home + "/.claude/local/node_modules", home + "/.npm-global/lib/node_modules", "/opt/homebrew/lib/node_modules",
      "/usr/local/lib/node_modules", "/usr/lib/node_modules"]
    for (const root of packages) {
      const path = root + "/@anthropic-ai/claude-code/package.json"
      try {
        if (!fs.exists(path)) continue
        const pkg = ctx.util.tryParseJson(fs.readText(path))
        const name = pkg && typeof pkg.name === "string" ? pkg.name : ""
        if ((name === "@anthropic-ai/claude-code" || name.startsWith("@anthropic-ai/claude-code-")) && semverParts(pkg.version)) {
          return pkg.version.trim()
        }
      } catch { /* Try the next install root. */ }
    }
    return null
  }

  // Claude Code version for the OAuth user agent. Running `claude --version`
  // is the last resort; its result (including failure) is returned as a cache
  // update, saved for a day once the usage response proves valid.
  function claudeCodeVersion(ctx, cache, nowMs) {
    const installed = installedClaudeVersion(ctx)
    if (installed) return {version: installed, cacheUpdate: null}
    const checkedAt = Number(cache && cache.claudeVersionCheckedAtMs)
    if (Number.isFinite(checkedAt) && checkedAt > 0 && nowMs >= checkedAt && nowMs - checkedAt < CLAUDE_VERSION_CACHE_MS) {
      return {version: semverParts(cache.claudeVersion) ? cache.claudeVersion : FALLBACK_CLAUDE_CODE_VERSION, cacheUpdate: null}
    }
    let version = null
    try {
      const result = ctx.host.command.run({program: "claude", args: ["--version"], timeoutMs: 3000})
      const match = result.status === 0 && /^\s*(\d+\.\d+\.\d+)(?:\s|$)/.exec(result.stdout || "")
      if (match) version = match[1]
    } catch (_) { /* The OAuth source also works without a local CLI. */ }
    return {version: version || FALLBACK_CLAUDE_CODE_VERSION,
      cacheUpdate: {claudeVersion: version, claudeVersionCheckedAtMs: nowMs}}
  }

  function fetchUsage(ctx, accessToken) {
    const oauthConfig = getOauthConfig(ctx)
    const cache = readLiveUsageCache(ctx)
    const now = Date.parse(ctx.nowIso)
    const checkedAt = Number(cache && cache.resetGrantsCheckedAtMs)
    const checkGrants = !Number.isFinite(checkedAt) || checkedAt <= 0 || now < checkedAt || now - checkedAt >= RESET_GRANTS_CHECK_INTERVAL_MS
    const userAgent = claudeCodeVersion(ctx, cache, now)
    const response = ctx.util.request({
      method: "GET",
      url: oauthConfig.usageUrl + (checkGrants ? "?cedar_ember=1&skip_spend=1" : ""),
      headers: {
        Authorization: "Bearer " + accessToken.trim(),
        Accept: "application/json",
        "Content-Type": "application/json",
        "anthropic-beta": "oauth-2025-04-20",
        "User-Agent": "claude-code/" + userAgent.version,
      },
      timeoutMs: 10000,
    })
    if (response.status >= 200 && response.status < 300) {
      const data = ctx.util.tryParseJson(response.bodyText)
      if (data && typeof data === "object" && !Array.isArray(data) && !data.error) {
        const validLines=[]
        addUsageWindowLines(ctx,data,validLines)
        if (!validLines.length) return response
        if (userAgent.cacheUpdate) writeLiveUsageCache(ctx, userAgent.cacheUpdate)
        const previousSpend = cache && cache.usageData && cache.usageData.extra_usage
        if (checkGrants && previousSpend) {
          // skip_spend=1 omits spend, so keep the last full reading's extra
          // usage rather than showing an uncapped account's spend as $0.
          data.extra_usage = previousSpend
          response.bodyText = JSON.stringify(data)
        }
        if (checkGrants || data.cedar_ember) {
          writeLiveUsageCache(ctx, {resetGrantsCheckedAtMs:now,resetGrantsBlock: data.cedar_ember || null})
        } else if (cache && cache.resetGrantsBlock) {
          data.cedar_ember = cache.resetGrantsBlock
          response.bodyText = JSON.stringify(data)
        }
      }
    }
    return response
  }

  function parseRetryAfterSeconds(headers) {
    if (!headers) return null
    const raw = headers["retry-after"] ?? headers["Retry-After"]
    if (raw === undefined || raw === null) return null
    const str = String(raw).trim()
    if (!str) return null
    // Retry-After can be a delay-seconds or HTTP-date (RFC 7231).
    // 0 means "retry immediately" — return 0 as a valid value.
    const seconds = /^\d+$/.test(str) ? Number(str) : NaN
    if (Number.isSafeInteger(seconds)) return seconds
    const dateMs = Date.parse(str)
    if (Number.isFinite(dateMs)) {
      const delay = Math.ceil((dateMs - Date.now()) / 1000)
      return delay > 0 ? delay : 0
    }
    return null
  }

  function livePlanLabel(ctx, creds) {
    const token = creds.oauth.accessToken
    const tokenHash = ctx.host.crypto.sha256(token)
    const cached = readLiveUsageCache(ctx)
    const looked = cached && cached.profileTokenHash === tokenHash
    const identified = !ctx.host.account || !!(cached && (cached.accountKey || cached.accountChecked)) || !!profileAccountKey(ctx, creds)
    if (looked && identified) return cached.livePlan || null
    let plan = looked && cached.livePlan || null
    const account = {}
    try {
      const result = ctx.util.requestJson({method: "GET", url: getOauthConfig(ctx).baseApiUrl + "/api/oauth/profile",
        headers: {Authorization: "Bearer " + token, Accept: "application/json", "anthropic-beta": "oauth-2025-04-20"}, timeoutMs: 3000})
      const profile = result.resp.status === 200 && result.json
      const org = profile && profile.organization
      if (org && typeof org === "object") {
        const type = cleanText(org.organization_type || org.organizationType)
        const tier = cleanText(org.rate_limit_tier || org.rateLimitTier) || creds.oauth.rateLimitTier
        if (type) plan = oauthPlanLabel(ctx, {oauth: {subscriptionType: type.replace(/^claude_/, ""), rateLimitTier: tier}})
      }
      if (profile && typeof profile === "object") {
        account.accountChecked = true
        account.accountKey = accountKey(ctx, profile.account && profile.account.uuid, org && org.uuid)
      }
    } catch (_) {
      ctx.host.log.warn("Claude profile unavailable; retaining credential plan.")
    }
    // Remember a missing plan, so an outage cannot add a request on every poll.
    // A missing identity is asked for again with the next usage request.
    writeLiveUsageCache(ctx, Object.assign({profileTokenHash: tokenHash, livePlan: plan}, account))
    return plan
  }

  function fmtRateLimitMinutes(seconds) {
    if (seconds <= 0) return "now"
    const mins = Math.ceil(seconds / 60)
    return mins + "m"
  }

  function hasLocalUsage(ctx) {
    return !!(ctx.host.localUsage && typeof ctx.host.localUsage.daily === "function")
  }

  // The host summarizes local logs in the background. Reading its result keeps
  // a quota probe from scanning every transcript again through ccusage. Returns
  // null only when the host cannot cover this log root, so ccusage still can.
  function queryLocalUsage(ctx, sinceStr, homePath) {
    if (!hasLocalUsage(ctx)) return null
    const opts = { since: sinceStr }
    if (homePath) opts.homePath = homePath
    const result = ctx.host.localUsage.daily(opts)
    if (result && result.status === "ok" && result.data && Array.isArray(result.data.daily)) {
      return { status: "ok", data: result.data, native: true }
    }
    if (result && result.status === "not_covered") return null
    // Still warming up: show no local totals this round rather than start a scan.
    return { status: (result && result.status) || "unavailable", data: null }
  }

  function queryTokenUsage(ctx, homePath) {
    if (!hasLocalUsage(ctx) && (!ctx.host.ccusage || typeof ctx.host.ccusage.query !== "function")) {
      return { status: "unavailable", data: null }
    }

    const since = new Date()
    // Inclusive range: today + previous 30 days = 31 calendar days.
    since.setDate(since.getDate() - 30)
    const y = since.getFullYear()
    const m = since.getMonth() + 1
    const d = since.getDate()
    const sinceStr = "" + y + (m < 10 ? "0" : "") + m + (d < 10 ? "0" : "") + d

    const queryOpts = { since: sinceStr }
    if (homePath) {
      queryOpts.homePath = homePath
    }

    const local = queryLocalUsage(ctx, sinceStr, homePath)
    if (local) return local

    const result = ctx.host.ccusage.query(queryOpts)
    if (!result || typeof result !== "object" || typeof result.status !== "string") {
      return { status: "runner_failed", data: null }
    }
    if (result.status !== "ok") {
      return { status: result.status, data: null }
    }
    if (!result.data || !Array.isArray(result.data.daily)) {
      return { status: "runner_failed", data: null }
    }
    return { status: "ok", data: result.data }
  }

  function adminIsoString(ms) {
    return new Date(ms).toISOString().replace(".000Z", "Z")
  }

  function adminRange(nowMs) {
    const now = new Date(nowMs)
    const todayStartMs = Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate())
    const startMs = todayStartMs - (ADMIN_DAILY_BUCKETS - 1) * 24 * 60 * 60 * 1000
    const endMs = todayStartMs + 24 * 60 * 60 * 1000
    return { startingAt: adminIsoString(startMs), endingAt: adminIsoString(endMs) }
  }

  function makeAdminUrl(baseUrl, params) {
    const query = []
    const keys = Object.keys(params)
    for (let i = 0; i < keys.length; i++) {
      const key = keys[i]
      const value = params[key]
      if (value === null || value === undefined || value === "") continue
      query.push(encodeURIComponent(key) + "=" + encodeURIComponent(String(value)))
    }
    return baseUrl + (query.length ? "?" + query.join("&") : "")
  }

  function makeAdminError(message, status, endpoint) {
    return {
      message,
      status,
      endpoint,
      authRejected: status === 401 || status === 403,
    }
  }

  function requestClaudeAdminJson(ctx, url, apiKey, endpoint) {
    let resp
    try {
      resp = ctx.util.request({
        method: "GET",
        url,
        headers: {
          "x-api-key": apiKey,
          "anthropic-version": ANTHROPIC_VERSION,
          Accept: "application/json",
          "User-Agent": "UsageStat/1.0",
        },
        timeoutMs: 20000,
      })
    } catch (e) {
      throw makeAdminError("Claude Admin API " + endpoint + " request failed: " + String(e), 0, endpoint)
    }

    if (ctx.util.isAuthStatus(resp.status)) {
      throw makeAdminError("Claude Admin API key invalid or missing required permissions.", resp.status, endpoint)
    }
    if (resp.status < 200 || resp.status >= 300) {
      throw makeAdminError("Claude Admin API " + endpoint + " failed (HTTP " + resp.status + ").", resp.status, endpoint)
    }

    const json = ctx.util.tryParseJson(resp.bodyText)
    if (!json) throw makeAdminError("Claude Admin API " + endpoint + " response invalid.", resp.status, endpoint)
    return json
  }

  function fetchClaudeAdminReport(ctx, apiKey, url, endpoint, groupBy) {
    const range = adminRange(Date.now())
    const buckets = []
    let nextPage = null
    const seenPages = {}
    let pageCount = 0

    do {
      pageCount += 1
      if (pageCount > ADMIN_MAX_PAGES) {
        throw makeAdminError("Claude Admin API " + endpoint + " pagination exceeded " + ADMIN_MAX_PAGES + " pages.", 200, endpoint)
      }

      const params = {
        starting_at: range.startingAt,
        ending_at: range.endingAt,
        bucket_width: "1d",
        limit: ADMIN_DAILY_BUCKETS,
        "group_by[]": groupBy,
      }
      if (nextPage) params.page = nextPage

      const json = requestClaudeAdminJson(ctx, makeAdminUrl(url, params), apiKey, endpoint)
      if (Array.isArray(json.data)) {
        for (let i = 0; i < json.data.length; i++) buckets.push(json.data[i])
      }

      if (!json.has_more) {
        nextPage = null
        continue
      }
      nextPage = cleanText(json.next_page)
      if (!nextPage) {
        throw makeAdminError("Claude Admin API " + endpoint + " pagination cursor missing.", 200, endpoint)
      }
      if (seenPages[nextPage]) {
        throw makeAdminError("Claude Admin API " + endpoint + " pagination cursor repeated.", 200, endpoint)
      }
      seenPages[nextPage] = true
    } while (nextPage)

    return buckets
  }

  function numberValue(value) {
    if (typeof value === "number" && Number.isFinite(value)) return value
    if (typeof value === "string" && value.trim()) {
      const parsed = Number(value.trim().replace(/,/g, ""))
      if (Number.isFinite(parsed)) return parsed
    }
    return null
  }

  function intValue(value) {
    const n = numberValue(value)
    return n === null ? 0 : Math.max(0, Math.floor(n))
  }

  function displayName(raw, fallback) {
    return cleanText(raw) || fallback
  }

  function dayKeyFromAdminDate(rawDate) {
    const ms = Date.parse(rawDate)
    if (!Number.isFinite(ms)) return null
    return new Date(ms).toISOString().slice(0, 10)
  }

  function adminDailyBucket(map, startingAt, endingAt) {
    const dayKey = dayKeyFromAdminDate(startingAt)
    if (!dayKey) return null
    if (!map[dayKey]) {
      map[dayKey] = {
        date: dayKey,
        startingAt,
        endingAt,
        costUSD: 0,
        inputTokens: 0,
        cacheCreationTokens: 0,
        cacheReadTokens: 0,
        outputTokens: 0,
        totalTokens: 0,
        costItems: {},
        models: {},
      }
    }
    return map[dayKey]
  }

  function addAdminModel(day, name, input, cacheCreation, cacheRead, output, total) {
    if (!day.models[name]) {
      day.models[name] = {
        modelName: name,
        inputTokens: 0,
        cacheCreationTokens: 0,
        cacheReadTokens: 0,
        outputTokens: 0,
        totalTokens: 0,
      }
    }
    const model = day.models[name]
    model.inputTokens += input
    model.cacheCreationTokens += cacheCreation
    model.cacheReadTokens += cacheRead
    model.outputTokens += output
    model.totalTokens += total
  }

  function cacheCreationTokenCount(cacheCreation) {
    if (!cacheCreation || typeof cacheCreation !== "object") return 0
    const total = intValue(cacheCreation.total_input_tokens)
    if (total > 0) return total
    return intValue(cacheCreation.ephemeral_1h_input_tokens) +
      intValue(cacheCreation.ephemeral_5m_input_tokens)
  }

  function makeClaudeAdminDaily(costBuckets, messageBuckets) {
    const map = {}

    for (let i = 0; i < costBuckets.length; i++) {
      const bucket = costBuckets[i] || {}
      const day = adminDailyBucket(map, bucket.starting_at, bucket.ending_at)
      if (!day) continue
      const results = Array.isArray(bucket.results) ? bucket.results : []
      for (let j = 0; j < results.length; j++) {
        const result = results[j] || {}
        const amount = numberValue(result.amount)
        const costUSD = amount === null ? 0 : amount / 100
        day.costUSD += costUSD
        const name = displayName(result.description || result.cost_type, "Claude API")
        day.costItems[name] = (day.costItems[name] || 0) + costUSD
      }
    }

    for (let i = 0; i < messageBuckets.length; i++) {
      const bucket = messageBuckets[i] || {}
      const day = adminDailyBucket(map, bucket.starting_at, bucket.ending_at)
      if (!day) continue
      const results = Array.isArray(bucket.results) ? bucket.results : []
      for (let j = 0; j < results.length; j++) {
        const result = results[j] || {}
        const input = intValue(result.uncached_input_tokens)
        const cacheCreation = cacheCreationTokenCount(result.cache_creation)
        const cacheRead = intValue(result.cache_read_input_tokens)
        const output = intValue(result.output_tokens)
        const total = input + cacheCreation + cacheRead + output
        day.inputTokens += input
        day.cacheCreationTokens += cacheCreation
        day.cacheReadTokens += cacheRead
        day.outputTokens += output
        day.totalTokens += total
        addAdminModel(day, displayName(result.model, "Claude API"), input, cacheCreation, cacheRead, output, total)
      }
    }

    return Object.keys(map)
      .sort()
      .map((key) => {
        const day = map[key]
        const modelBreakdowns = Object.keys(day.models)
          .map((name) => day.models[name])
          .sort((a, b) => b.totalTokens - a.totalTokens || a.modelName.localeCompare(b.modelName))
        const costItems = Object.keys(day.costItems)
          .map((name) => ({ name, costUSD: day.costItems[name] }))
          .sort((a, b) => b.costUSD - a.costUSD || a.name.localeCompare(b.name))
        return {
          date: day.date,
          inputTokens: day.inputTokens,
          cacheCreationTokens: day.cacheCreationTokens,
          cacheReadTokens: day.cacheReadTokens,
          outputTokens: day.outputTokens,
          totalTokens: day.totalTokens,
          costUSD: day.costUSD,
          totalCost: day.costUSD,
          modelsUsed: modelBreakdowns.map((model) => model.modelName),
          modelBreakdowns,
          costItems,
        }
      })
  }

  function fetchClaudeAdminUsage(ctx, apiKey) {
    const costs = fetchClaudeAdminReport(ctx, apiKey, ADMIN_COST_REPORT_URL, "cost_report", "description")
    const messages = fetchClaudeAdminReport(ctx, apiKey, ADMIN_MESSAGES_USAGE_URL, "messages", "model")
    return makeClaudeAdminDaily(costs, messages)
  }

  function fmtTokens(n) {
    const abs = Math.abs(n)
    const sign = n < 0 ? "-" : ""
    const units = [
      { threshold: 1e9, divisor: 1e9, suffix: "B" },
      { threshold: 1e6, divisor: 1e6, suffix: "M" },
      { threshold: 1e3, divisor: 1e3, suffix: "K" },
    ]
    for (let i = 0; i < units.length; i++) {
      const unit = units[i]
      if (abs >= unit.threshold) {
        const scaled = abs / unit.divisor
        const formatted = scaled >= 10
          ? Math.round(scaled).toString()
          : scaled.toFixed(1).replace(/\.0$/, "")
        return sign + formatted + unit.suffix
      }
    }
    return sign + Math.round(abs).toString()
  }

  function dayKeyFromDate(date) {
    const year = date.getFullYear()
    const month = date.getMonth() + 1
    const day = date.getDate()
    return year + "-" + (month < 10 ? "0" : "") + month + "-" + (day < 10 ? "0" : "") + day
  }

  function dayKeyFromUsageDate(rawDate) {
    if (typeof rawDate !== "string") return null
    const value = rawDate.trim()
    if (!value) return null

    const isoMatch = value.match(/^(\d{4})-(\d{2})-(\d{2})$/)
    if (isoMatch) {
      return isoMatch[1] + "-" + isoMatch[2] + "-" + isoMatch[3]
    }

    const isoDatePrefixMatch = value.match(/^(\d{4})-(\d{2})-(\d{2})(?:[Tt\s]|$)/)
    if (isoDatePrefixMatch) {
      return isoDatePrefixMatch[1] + "-" + isoDatePrefixMatch[2] + "-" + isoDatePrefixMatch[3]
    }

    const compactMatch = value.match(/^(\d{4})(\d{2})(\d{2})$/)
    if (compactMatch) {
      return compactMatch[1] + "-" + compactMatch[2] + "-" + compactMatch[3]
    }

    const ms = Date.parse(value)
    if (!Number.isFinite(ms)) return null
    return dayKeyFromDate(new Date(ms))
  }

  function usageCostUsd(day) {
    if (!day || typeof day !== "object") return null

    if (day.totalCost != null) {
      const totalCost = Number(day.totalCost)
      if (Number.isFinite(totalCost)) return totalCost
    }

    if (day.costUSD != null) {
      const costUSD = Number(day.costUSD)
      if (Number.isFinite(costUSD)) return costUSD
    }

    return null
  }

  function costAndTokensLabel(data, opts) {
    const includeZeroTokens = !!(opts && opts.includeZeroTokens)
    const parts = []
    // A partly priced day shows its known cost as a lower bound.
    if (data.costUSD != null) parts.push("$" + data.costUSD.toFixed(2) + (data.costKnown === false ? "+" : ""))
    if (data.tokens > 0 || (includeZeroTokens && data.tokens === 0)) {
      parts.push(fmtTokens(data.tokens) + " tokens")
    }
    return parts.join(" · ")
  }

  function usageDayLabel(rawDate) {
    const key = dayKeyFromUsageDate(rawDate)
    if (!key) return String(rawDate || "").slice(0, 10) || "Usage"
    const month = Number(key.slice(5, 7))
    const day = Number(key.slice(8, 10))
    return month + "/" + day
  }

  function collectUsageChartPoints(daily) {
    const hasCost = daily.some((day) => {
      const cost = usageCostUsd(day)
      return cost !== null && cost > 0
    })
    const points = []
    for (let i = 0; i < daily.length; i++) {
      const day = daily[i]
      const tokens = Number(day && day.totalTokens)
      if (!Number.isFinite(tokens) || tokens < 0) continue
      const key = dayKeyFromUsageDate(day.date)
      if (!key) continue
      const cost = usageCostUsd(day) || 0
      points.push({
        key: key,
        label: usageDayLabel(day.date),
        value: hasCost ? cost : tokens,
        valueLabel: hasCost
          ? "$" + cost.toFixed(2) + (day.costKnown === false ? "+" : "") + " · " + fmtTokens(tokens) + " tokens"
          : fmtTokens(tokens) + " tokens",
      })
    }
    return points
      .sort((a, b) => a.key.localeCompare(b.key))
      .slice(-31)
      .map((point) => ({
        label: point.label,
        value: point.value,
        valueLabel: point.valueLabel,
      }))
  }

  function pushUsageChartLine(lines, ctx, daily, note) {
    const points = collectUsageChartPoints(daily)
    if (points.length === 0) return
    lines.push(ctx.line.barChart({
      label: "Usage Trend",
      points: points,
      note: note || "Estimated from local Claude logs at API rates.",
      color: "#DE7356",
    }))
  }

  function persistUsageDaily(ctx, daily, displayName, source) {
    if (!ctx.host.usageDaily || typeof ctx.host.usageDaily.ingest !== "function") return
    if (!daily || !daily.length) return
    try {
      const payload = { displayName: displayName, daily: daily }
      if (source) payload.source = source
      ctx.host.usageDaily.ingest(payload)
    } catch (e) { /* ignore */ }
  }

  function pushDayUsageLine(lines, ctx, label, dayEntry) {
    const tokens = Number(dayEntry && dayEntry.totalTokens) || 0
    const cost = usageCostUsd(dayEntry)
    if (tokens > 0 || cost !== null) {
      lines.push(ctx.line.text({
        label: label,
        value: costAndTokensLabel(
          { tokens: tokens, costUSD: cost === null ? 0 : cost, costKnown: dayEntry && dayEntry.costKnown },
          { includeZeroTokens: true }
        )
      }))
      return
    }

    lines.push(ctx.line.text({
      label: label,
      value: costAndTokensLabel({ tokens: 0, costUSD: 0 }, { includeZeroTokens: true })
    }))
  }

  function summarizeUsageDaily(daily) {
    const summary = { tokens: 0, costUSD: 0, hasCost: false, costKnown: true }
    const selectedDaily = (daily || []).slice(-30)
    for (let i = 0; i < selectedDaily.length; i++) {
      const day = selectedDaily[i]
      const dayTokens = Number(day && day.totalTokens)
      if (Number.isFinite(dayTokens)) summary.tokens += dayTokens
      const dayCost = usageCostUsd(day)
      if (dayCost !== null) {
        summary.costUSD += dayCost
        summary.hasCost = true
      }
      if (day && day.costKnown === false) summary.costKnown = false
    }
    return summary
  }

  function appendUsageDailyLines(lines, ctx, daily, chartNote) {
    if (!daily || !daily.length) return false
    const now = new Date()
    const todayKey = dayKeyFromDate(now)
    const yesterday = new Date(now.getTime())
    yesterday.setDate(yesterday.getDate() - 1)
    const yesterdayKey = dayKeyFromDate(yesterday)

    let todayEntry = null
    let yesterdayEntry = null
    for (let i = 0; i < daily.length; i++) {
      const usageDayKey = dayKeyFromUsageDate(daily[i].date)
      if (usageDayKey === todayKey) {
        todayEntry = daily[i]
        continue
      }
      if (usageDayKey === yesterdayKey) {
        yesterdayEntry = daily[i]
      }
    }

    pushDayUsageLine(lines, ctx, "Today", todayEntry)
    pushDayUsageLine(lines, ctx, "Yesterday", yesterdayEntry)

    const summary = summarizeUsageDaily(daily)
    if (summary.tokens > 0 || summary.hasCost) {
      lines.push(ctx.line.text({
        label: "Last 30 Days",
        value: costAndTokensLabel({
          tokens: summary.tokens,
          costUSD: summary.hasCost ? summary.costUSD : null,
          costKnown: summary.costKnown,
        }, { includeZeroTokens: true })
      }))
    }

    pushUsageChartLine(lines, ctx, daily, chartNote)
    return summary.tokens > 0 || summary.hasCost
  }

  // ── Web mode helpers ───────────────────────────────────────────────────────

  function extractSessionKey(value) {
    if (!value) return null
    const raw = String(value).trim()
    if (!raw) return null
    const cookieMatch = raw.match(/(?:^|;\s*)sessionKey=([^;]+)/i)
    if (cookieMatch && cookieMatch[1]) return cookieMatch[1].trim() || null
    const bare = raw.replace(/^sessionKey=/i, "").trim()
    return bare || null
  }

  function providerCookieHeader(ctx) {
    if (ctx.provider && typeof ctx.provider.cookieHeader === "string") {
      return ctx.provider.cookieHeader
    }
    return null
  }

  function getSessionKey(ctx) {
    const candidates = [
      providerCookieHeader(ctx),
      readEnvText(ctx, "CLAUDE_AI_SESSION_KEY"),
      readEnvText(ctx, "CLAUDE_WEB_SESSION_KEY"),
    ]
    for (let i = 0; i < candidates.length; i++) {
      const key = extractSessionKey(candidates[i])
      if (key) return key
    }
    return null
  }

  function buildWebHeaders(ctx, sessionKey) {
    const configured = providerCookieHeader(ctx)
    const cookie = configured && extractSessionKey(configured) === sessionKey && configured.includes("=")
      ? configured : "sessionKey=" + sessionKey
    return {
      Cookie: cookie,
      Accept: "application/json",
      Origin: "https://claude.ai",
      Referer: "https://claude.ai/settings/usage",
      "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/144.0.0.0 Safari/537.36",
      "anthropic-client-platform": "web_claude_ai",
    }
  }

  function checkWebResponse(resp) {
    const headers = resp.headers || {}
    const challenge = String(headers["cf-mitigated"] || headers["Cf-Mitigated"] || "").toLowerCase() === "challenge"
      || /<title>\s*just a moment|\/cdn-cgi\/challenge-platform\//i.test(String(resp.bodyText || "").slice(0,65536))
    if (resp.status === 403 && challenge) {
      throw "Claude web usage is blocked by a Cloudflare browser challenge. Your Claude login has not been rejected."
    }
    if (resp.status === 429) {
      const error = new Error("Claude web usage updates are temporarily rate-limited, not your message allowance.")
      error.retryAfterSeconds = parseRetryAfterSeconds(headers)
      throw error
    }
  }

  function fetchWebUsage(ctx, sessionKey) {
    const headers = buildWebHeaders(ctx, sessionKey)

    let orgResp
    try {
      orgResp = ctx.util.request({
        method: "GET",
        url: CLAUDE_WEB_BASE_URL + "/organizations",
        headers: headers,
        timeoutMs: 10000,
      })
    } catch (e) {
      ctx.host.log.error("web mode: org request failed: " + String(e))
      throw "Web usage request failed. Check your connection."
    }

    checkWebResponse(orgResp)
    if (orgResp.status === 401 || orgResp.status === 403) {
      throw "Web session invalid or expired. Set CLAUDE_AI_SESSION_KEY to your claude.ai sessionKey cookie."
    }
    if (orgResp.status < 200 || orgResp.status >= 300) {
      throw "Web usage request failed (HTTP " + orgResp.status + "). Try again later."
    }

    const orgs = ctx.util.tryParseJson(orgResp.bodyText)
    if (!Array.isArray(orgs) || orgs.length === 0) {
      throw "No Claude organizations found in web response."
    }
    let orgId = null
    let usageData = null
    let lastUsageStatus = null
    for (let i = 0; i < orgs.length; i++) {
      const candidateOrgId = orgs[i] && orgs[i].uuid
      if (!candidateOrgId) continue

      let usageResp
      try {
        usageResp = ctx.util.request({
          method: "GET",
          url: CLAUDE_WEB_BASE_URL + "/organizations/" + candidateOrgId + "/usage",
          headers: headers,
          timeoutMs: 10000,
        })
      } catch (e) {
        ctx.host.log.error("web mode: usage request failed: " + String(e))
        throw "Web usage request failed. Check your connection."
      }

      lastUsageStatus = usageResp.status
      checkWebResponse(usageResp)
      if (usageResp.status === 401 || usageResp.status === 403) {
        ctx.host.log.info("web mode: usage unavailable for org " + candidateOrgId + " (HTTP " + usageResp.status + ")")
        continue
      }
      if (usageResp.status < 200 || usageResp.status >= 300) {
        throw "Web usage request failed (HTTP " + usageResp.status + "). Try again later."
      }

      const parsedUsageData = ctx.util.tryParseJson(usageResp.bodyText)
      if (!parsedUsageData) throw "Web usage response invalid. Try again later."
      orgId = candidateOrgId
      usageData = parsedUsageData
      break
    }

    if (!usageData) {
      if (lastUsageStatus === 401) {
        throw "Web session invalid or expired. Set CLAUDE_AI_SESSION_KEY to your claude.ai sessionKey cookie."
      }
      if (lastUsageStatus === 403) {
        throw "No Claude organization with usage access found for this web session."
      }
      throw "Organization UUID missing in web response."
    }

    let accountInfo = null
    try {
      const accResp = ctx.util.request({
        method: "GET",
        url: CLAUDE_WEB_BASE_URL + "/account",
        headers: headers,
        timeoutMs: 5000,
      })
      if (accResp.status >= 200 && accResp.status < 300) {
        accountInfo = ctx.util.tryParseJson(accResp.bodyText)
      }
    } catch {
      // Account info is optional
    }

    ctx.host.log.info("web mode: usage fetched for org " + orgId)
    return { usageData: usageData, accountInfo: accountInfo, orgId: orgId }
  }

  function loadWebUsageData(ctx, sessionKey, nowMs) {
    const liveCache = readLiveUsageCache(ctx)
    if (liveCache && Number(liveCache.webRetryAtMs) > nowMs) {
      throw liveCache.webError || "Claude web usage updates are temporarily unavailable."
    }
    const cachedLastWebUsageFetchMs = Number(liveCache && liveCache.lastWebUsageFetchMs) || 0
    const effectiveLastWebUsageFetchMs = Math.max(lastWebUsageFetchMs, cachedLastWebUsageFetchMs)
    const cached = cachedWebUsageData || (liveCache && liveCache.usageSource === "web" && cachedLiveUsageData(liveCache, nowMs))
    if (cached && nowMs - effectiveLastWebUsageFetchMs < MIN_USAGE_FETCH_INTERVAL_MS) {
      lastWebUsageFetchMs = effectiveLastWebUsageFetchMs
      ctx.host.log.info(
        "web usage fetch skipped: last fetch was " +
        Math.round((nowMs - effectiveLastWebUsageFetchMs) / 1000) + "s ago"
      )
      return { data: cached, plan: liveCache && liveCache.webPlan || null }
    }

    lastWebUsageFetchMs = nowMs
    let result
    try {
      result = fetchWebUsage(ctx, sessionKey)
      const validLines = []
      addUsageWindowLines(ctx, result.usageData, validLines)
      if (!validLines.length) throw "Web usage response invalid. Try again later."
    } catch (error) {
      const delay = error && Number.isFinite(error.retryAfterSeconds) ? error.retryAfterSeconds * 1000 : MIN_USAGE_FETCH_INTERVAL_MS
      writeLiveUsageCache(ctx, {lastWebUsageFetchMs: nowMs, webRetryAtMs: nowMs + Math.max(MIN_USAGE_FETCH_INTERVAL_MS, delay),
        webError: error && error.message || String(error)})
      throw error
    }
    cachedWebUsageData = result.usageData
    let plan = null
    const tier = webPlanTier(result.accountInfo, result.orgId)
    if (tier) plan = webTierToPlanLabel(tier)
    const orgHash = ctx.host.crypto.sha256(String(result.orgId))
    const webAccountKey = accountKey(ctx, result.accountInfo && result.accountInfo.uuid, result.orgId) ||
      (liveCache && liveCache.webOrgHash === orgHash && liveCache.webAccountKey) || null
    writeLiveUsageCache(ctx, {
      webAccountKey: webAccountKey, webOrgHash: orgHash,
      usageData: result.usageData,
      usageSource: "web",
      usageFetchedAtMs: nowMs,
      lastWebUsageFetchMs: nowMs,
      webRetryAtMs: 0, webError: null, webPlan: plan,
    })
    return { data: result.usageData, plan: plan }
  }

  // The plan belongs to the organization whose usage was read: its membership's
  // tier (else the first membership's), with the account-level tier last.
  function webPlanTier(account, orgId) {
    if (!account || typeof account !== "object") return null
    const memberships = Array.isArray(account.memberships) ? account.memberships : []
    const orgOf = (membership) => membership && typeof membership === "object" &&
      membership.organization && typeof membership.organization === "object" ? membership.organization : null
    const chosen = memberships.find((membership) => {
      const org = orgOf(membership)
      return org && typeof org.uuid === "string" && org.uuid.trim() === String(orgId || "").trim()
    }) || memberships[0]
    const org = orgOf(chosen)
    return cleanText(org && org.rate_limit_tier) || cleanText(account.rate_limit_tier)
  }

  function webTierToPlanLabel(tier) {
    const t = (tier || "").toLowerCase()
    if (t === "free") return "Claude Free"
    if (t === "pro" || t === "claude_pro") return "Claude Pro"
    if (t === "claude_max_5" || t === "claude_max_5x") return "Claude Max 5x"
    if (t === "claude_max_20" || t === "claude_max_20x") return "Claude Max 20x"
    if (t === "max") return "Claude Max"
    if (t === "team") return "Claude Team"
    if (t === "enterprise") return "Claude Enterprise"
    return "Claude (" + tier + ")"
  }

  // ── Usage window rendering ─────────────────────────────────────────────────

  function pickUsageWindow(data, aliases) {
    for (let i = 0; i < aliases.length; i++) {
      const w = data[aliases[i]]
      if (w && typeof w === "object") return w
    }
    return null
  }

  function moneyMajorUnits(value) {
    if (typeof value !== "number" && typeof value !== "string") return null
    if (typeof value === "string" && !value.trim()) return null
    const n = Number(value)
    if (!Number.isFinite(n)) return null
    // Claude usage APIs return Extra usage amounts in minor units (cents).
    return Math.round(n) / 100
  }

  function currencySymbol(code) {
    const c = String(code || "").trim().toUpperCase()
    if (c === "EUR") return "€"
    if (c === "GBP") return "£"
    if (c === "JPY") return "¥"
    return "$"
  }

  function formatMoneyAmount(value, code) {
    if (typeof value !== "number" || !Number.isFinite(value)) return ""
    const symbol = currencySymbol(code)
    return symbol + value.toFixed(2).replace(/\.00$/, "")
  }

  function nextMonthResetIso(nowIso) {
    const now = new Date(nowIso || Date.now())
    if (Number.isNaN(now.getTime())) return null
    return new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() + 1, 1, 0, 0, 0)).toISOString()
  }

  function formatMonthDay(iso) {
    if (!iso) return null
    const d = new Date(iso)
    if (Number.isNaN(d.getTime())) return null
    const months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
    return months[d.getUTCMonth()] + " " + String(d.getUTCDate())
  }

  function currentUsageWindow(data, kind, fallback) {
    const entries = Array.isArray(data.limits) ? data.limits.filter((entry) =>
      entry && entry.kind === kind && Number.isFinite(entry.percent) &&
      !(entry.scope && (entry.scope.model || entry.scope.surface))) : []
    const entry = entries.find((item) => item.is_active === true) || entries[0]
    return entry ? { utilization: entry.percent, resets_at: entry.resets_at } : fallback
  }

  // How this week's usage splits across Claude products. Any malformed row,
  // repeated key, or shares that do not compose the week (whole-number shares
  // may round up to 2 points from 100) drop the whole breakdown. Returns the
  // nonzero products, largest first, keeping response order for ties.
  function weeklyProductBreakdown(raw) {
    if (!raw || typeof raw !== "object" || !Array.isArray(raw.rows)) return null
    const seen = {}
    const products = []
    let sum = 0
    for (const row of raw.rows) {
      if (!row || typeof row !== "object") return null
      const key = typeof row.key === "string" ? row.key.trim() : ""
      const percent = row.percent
      if (!key || typeof percent !== "number" || !Number.isFinite(percent) || percent < 0 || percent > 100) return null
      if (row.display_name != null && typeof row.display_name !== "string") return null
      if (Object.prototype.hasOwnProperty.call(seen, key)) return null
      seen[key] = true
      sum += percent
      const name = typeof row.display_name === "string" && row.display_name.trim() ? row.display_name.trim() : key
      products.push({ key, name, percent })
    }
    if (Math.abs(sum - 100) > 2) return null
    return products.filter((product) => product.percent > 0)
      .map((product, index) => ({ product, index }))
      .sort((a, b) => b.product.percent - a.product.percent || a.index - b.index)
      .map((entry) => entry.product)
  }

  function formatSharePercent(value) {
    return (Number.isInteger(value) ? String(value) : value.toFixed(1).replace(/\.0$/, "")) + "%"
  }

  function addUsageWindowLines(ctx, data, lines, plan) {
    const settings = ctx.provider && ctx.provider.settings || {}
    const fiveHour = currentUsageWindow(data, "session", data.five_hour)
    if (fiveHour && Number.isFinite(fiveHour.utilization)) {
      lines.push(ctx.line.progress({
        label: "Session",
        used: fiveHour.utilization,
        limit: 100,
        format: { kind: "percent" },
        resetsAt: ctx.util.toIso(fiveHour.resets_at),
        periodDurationMs: 5 * 60 * 60 * 1000,
      }))
    }

    const sevenDay = currentUsageWindow(data, "weekly_all", data.seven_day)
    if (sevenDay && Number.isFinite(sevenDay.utilization)) {
      lines.push(ctx.line.progress({
        label: "Weekly",
        used: sevenDay.utilization,
        limit: 100,
        format: { kind: "percent" },
        resetsAt: ctx.util.toIso(sevenDay.resets_at),
        periodDurationMs: 7 * 24 * 60 * 60 * 1000,
      }))
      const products = weeklyProductBreakdown(data.seven_day_breakdown)
      if (products && products.length) {
        // Shares of this week's usage, not separate quotas.
        lines.push(ctx.line.text({ label: "Usage breakdown", value: "Share of weekly usage" }))
        for (const product of products) {
          lines.push(ctx.line.text({ label: product.name, value: formatSharePercent(product.percent) }))
        }
      }
    }

    const sevenDaySonnet = data.seven_day_sonnet
    if (settings.showModelQuotas === true && sevenDaySonnet && Number.isFinite(sevenDaySonnet.utilization)) {
      lines.push(ctx.line.progress({
        label: "Sonnet",
        used: sevenDaySonnet.utilization,
        limit: 100,
        format: { kind: "percent" },
        resetsAt: ctx.util.toIso(sevenDaySonnet.resets_at),
        periodDurationMs: 7 * 24 * 60 * 60 * 1000,
      }))
    }

    const sevenDayOpus = data.seven_day_opus
    if (settings.showModelQuotas === true && sevenDayOpus && Number.isFinite(sevenDayOpus.utilization)) {
      lines.push(ctx.line.progress({
        label: "Opus",
        used: sevenDayOpus.utilization,
        limit: 100,
        format: { kind: "percent" },
        resetsAt: ctx.util.toIso(sevenDayOpus.resets_at),
        periodDurationMs: 7 * 24 * 60 * 60 * 1000,
      }))
    }

    if (settings.showModelQuotas === true && Array.isArray(data.limits)) {
      for (const entry of data.limits) {
        if (!entry || entry.kind !== "weekly_scoped" || !Number.isFinite(entry.percent)) continue
        const model = entry.scope && entry.scope.model && entry.scope.model.display_name
        if (typeof model !== "string" || !model.trim() || lines.some((line) => line.label === model.trim())) continue
        lines.push(ctx.line.progress({ label: model.trim(), used: entry.percent, limit: 100,
          format: { kind: "percent" }, resetsAt: ctx.util.toIso(entry.resets_at), periodDurationMs: 7 * 24 * 60 * 60 * 1000 }))
      }
    }

    // Routines: check canonical name first, then legacy aliases
    const routinesWindow = pickUsageWindow(data, [
      "seven_day_routines",
      "seven_day_cowork",
      "seven_day_claude_routines",
    ])
    if (settings.hideDailyRoutines !== true && routinesWindow && Number.isFinite(routinesWindow.utilization)) {
      lines.push(ctx.line.progress({
        label: "Routines",
        used: routinesWindow.utilization,
        limit: 100,
        format: { kind: "percent" },
        resetsAt: ctx.util.toIso(routinesWindow.resets_at),
        periodDurationMs: 7 * 24 * 60 * 60 * 1000,
      }))
    }

    const grants = data.cedar_ember
    if (grants && typeof grants === "object" && !Array.isArray(grants)) {
      let count = 0
      const expiries = []
      if (grants.eligible === true && Array.isArray(grants.grants)) {
        for (const grant of grants.grants) {
          if (!grant || !Number.isSafeInteger(grant.resets_left) || grant.resets_left <= 0) continue
          const end = ctx.util.toIso(grant.ends_at)
          if (end && Date.parse(end) <= Date.parse(ctx.nowIso)) continue
          if (!Number.isSafeInteger(count + grant.resets_left)) continue
          count += grant.resets_left
          if (end) expiries.push(end + " (" + grant.resets_left + ")")
        }
      }
      lines.push(ctx.line.text({label: "Rate Limit Resets", value: count + " available",
        subtitle: expiries.length ? "Expires " + expiries.sort().join(", ") : undefined}))
    }

    const cloud = data.iguana_necktie
    if (cloud && typeof cloud === 'object' && !Array.isArray(cloud)) {
      const limit = cloud.limit_dollars, used = cloud.used_dollars
      const remaining = cloud.remaining_dollars != null ? cloud.remaining_dollars
        : typeof used === 'number' ? limit - used : null
      const validMoney = value => typeof value === 'number' && Number.isFinite(value) && value >= 0 && value <= limit
      const expires = cloud.resets_at == null ? null : ctx.util.toIso(cloud.resets_at)
      if (typeof limit === 'number' && Number.isFinite(limit) && limit > 0 && validMoney(remaining) &&
          (used == null || validMoney(used)) && (cloud.resets_at == null || expires) &&
          (cloud.locked_reason == null || typeof cloud.locked_reason === 'string')) {
        const expired = expires && Date.parse(expires) <= Date.parse(ctx.nowIso)
        const locked = typeof cloud.locked_reason === 'string' && cloud.locked_reason.trim()
        lines.push(ctx.line.text({label:'Cloud credits',value:expired ? 'Expired' : locked ? 'Unavailable' : '$'+remaining.toFixed(2)+' remaining',
          subtitle:expires ? (expired ? 'Expired ' : 'Expires ')+expires : undefined}))
      }
    }

    if (data.extra_usage && data.extra_usage.is_enabled) {
      const used = moneyMajorUnits(data.extra_usage.used_credits)
      const limit = moneyMajorUnits(data.extra_usage.monthly_limit)
      const currency = data.extra_usage.currency || data.extra_usage.currency_code || data.extra_usage.currencyCode || "USD"
      const resetIso = ctx.util.toIso(
        data.extra_usage.resets_at ||
        data.extra_usage.reset_at ||
        data.extra_usage.resetsAt ||
        data.extra_usage.resetAt ||
        data.extra_usage.monthly_reset_at ||
        data.extra_usage.monthlyResetAt ||
        data.extra_usage.period_end ||
        data.extra_usage.periodEnd ||
        data.extra_usage.billing_cycle_end ||
        data.extra_usage.billingCycleEnd
      ) || nextMonthResetIso(ctx.nowIso)
      const resetText = formatMonthDay(resetIso)
      // Enterprise extra usage is the organization's spend, not an add-on.
      const label = typeof plan === "string" && /^(Claude )?Enterprise\b/.test(plan) ? "Spend" : "Extra usage spent"
      const uncapped = data.extra_usage.monthly_limit === null

      if (typeof used === "number" && typeof limit === "number" && limit > 0) {
        const pct = Math.round((used / limit) * 100)
        let value = formatMoneyAmount(used, currency) + " / " + formatMoneyAmount(limit, currency)
        value += " (" + pct + "% used"
        if (resetText) value += ", resets " + resetText
        value += ")"
        lines.push(ctx.line.text({ label: label, value: value }))
      } else if (typeof used === "number" && (used > 0 || uncapped)) {
        // An enabled extra usage without a monthly limit is uncapped, so this
        // month's spend is the whole reading, including $0.
        let value = formatMoneyAmount(used, currency) + (uncapped ? " this month" : "")
        if (resetText) value += " (resets " + resetText + ")"
        lines.push(ctx.line.text({ label: label, value: value }))
      }
    }
  }

  function oauthPlanLabel(ctx, creds) {
    if (!creds || !creds.oauth || !creds.oauth.subscriptionType) return null
    const basePlan = ctx.fmt.planLabel(creds.oauth.subscriptionType)
    if (!basePlan) return null

    const rlt = String(creds.oauth.rateLimitTier || "")
    // Max at the 20x tier is sold as Ultra; plain Max needs no 5x suffix.
    if (basePlan === "Ultra" || basePlan === "Max" && /ultra|20x/i.test(rlt)) return "Ultra"
    if (basePlan === "Max") return basePlan
    let tierSuffix = ""
    const tierMatch = rlt.match(/(\d+)x/)
    if (tierMatch) {
      tierSuffix = " " + tierMatch[1] + "x"
    }
    return basePlan + tierSuffix
  }

  // ── probe() ────────────────────────────────────────────────────────────────

  function readNativeQuota(ctx, creds, probe) {
    // Never borrow the machine's ambient CLI account for a named account or an
    // inference-only token. The native host also verifies the profile token.
    if (!creds || creds.source !== "file" || !hasProfileScope(creds)) return null
    const host = ctx.host.claude
    const read = host && host[probe ? "probeQuota" : "readQuota"]
    if (typeof read !== "function") return null
    try {
      const raw = read(ctx.host.crypto.sha256(creds.oauth.accessToken), ctx.provider && ctx.provider.workspaceId || null)
      const result = typeof raw === "string" ? ctx.util.tryParseJson(raw) : raw
      if (!result || !result.data || !Number.isFinite(result.fetchedAtMs)) return null
      const age = Date.now() - result.fetchedAtMs
      if (age < 0 || age > MIN_USAGE_FETCH_INTERVAL_MS) return null
      if (result.source !== "cli" && result.source !== "cli-cache") return null
      const valid = []
      addUsageWindowLines(ctx, result.data, valid)
      return valid.length ? result : null
    } catch (e) {
      ctx.host.log.info("Claude CLI quota unavailable: " + String(e))
      return null
    }
  }

  function probe(ctx) {
    const creds = loadCredentials(ctx)
    const sessionKey = getSessionKey(ctx)
    const adminApiKey = readClaudeAdminApiKey(ctx)
    const hasOAuth = !!(creds && creds.oauth && creds.oauth.accessToken && creds.oauth.accessToken.trim())
    const sourceMode = String(ctx.sourceMode || "auto").toLowerCase()
    const wantsAuto = sourceMode === "auto"
    const wantsWeb = sourceMode === "web"
    const wantsOAuth = sourceMode === "oauth"
    const wantsCli = sourceMode === "cli"
    const wantsLocal = sourceMode === "local"
    const wantsApi = sourceMode === "api"

    if (wantsWeb && !sessionKey) {
      ctx.host.log.error("web mode requested but no session key found")
      throw "Web session missing. Set CLAUDE_AI_SESSION_KEY to your claude.ai sessionKey cookie."
    }
    if (wantsOAuth && !hasOAuth) {
      ctx.host.log.error("oauth mode requested but no OAuth credentials found")
      throw "Not logged in. Run `claude` to authenticate."
    }
    if (wantsApi && !adminApiKey) {
      ctx.host.log.error("api mode requested but no Claude Admin API key found")
      throw "Claude API usage needs an Anthropic Admin API key. Set ANTHROPIC_ADMIN_KEY."
    }
    const noLiveCredentials = !hasOAuth && !sessionKey && !adminApiKey
    bindUsageCache(ctx, creds, sessionKey)
    const nowMs = Date.now()
    const liveCache = readLiveUsageCache(ctx)
    const homePath = getClaudeHomeOverride(ctx)
    let data = null
    let quotaSource = null
    let quotaFetchedAtMs = null
    let lines = []
    let plan = null
    let rateLimited = false
    let retryAfterSeconds = null

    if (hasOAuth) {
      plan = oauthPlanLabel(ctx, creds)
      if (liveCache && liveCache.profileTokenHash === ctx.host.crypto.sha256(creds.oauth.accessToken) && liveCache.livePlan) plan = liveCache.livePlan
    }

    let nativeQuota = null
    // Known before any request, so a failed reading still names its account.
    useAccount(ctx, profileAccountKey(ctx, creds) || liveCache && liveCache.accountKey)
    if (wantsAuto || wantsCli) {
      nativeQuota = readNativeQuota(ctx, creds, false)
      const cooldownUntil = Math.max(rateLimitedUntilMs, Number(liveCache && liveCache.rateLimitedUntilMs) || 0)
      const apiFetchedAt = Number(liveCache && liveCache.usageFetchedAtMs) || 0
      const freshApi = cachedLiveUsageData(liveCache, nowMs) && apiFetchedAt <= nowMs && nowMs - apiFetchedAt < MIN_USAGE_FETCH_INTERVAL_MS
      if (!nativeQuota && wantsCli && nowMs >= cooldownUntil) {
        nativeQuota = readNativeQuota(ctx, creds, true)
      }
      // Prefer the newer complete observation; passive reads never clear an
      // HTTP Retry-After deadline or rewrite the REST cache's fetch timestamp.
      if (nativeQuota && !wantsCli && freshApi && apiFetchedAt > nativeQuota.fetchedAtMs) nativeQuota = null
    }

    try {
      if (wantsLocal) {
        ctx.host.log.info("local mode requested; skipping live usage fetch")
      } else if (wantsApi) {
        ctx.host.log.info("api mode requested; skipping live quota fetch")
      } else if (nativeQuota) {
        data = nativeQuota.data
        quotaSource = nativeQuota.source
        quotaFetchedAtMs = nativeQuota.fetchedAtMs
      } else if (wantsCli) {
        const cooldownUntil = Math.max(rateLimitedUntilMs, Number(liveCache && liveCache.rateLimitedUntilMs) || 0)
        if (nowMs < cooldownUntil) {
          rateLimited = true
          retryAfterSeconds = Math.ceil((cooldownUntil - nowMs) / 1000)
          data = cachedLiveUsageData(liveCache, nowMs)
        } else {
          throw "Claude CLI returned no fresh quota data. Usage checks may be temporarily unavailable."
        }
      } else if (hasOAuth && !wantsWeb) {
        quotaSource = "oauth"
        // ── OAuth mode ───────────────────────────────────────────────────────
        let accessToken = creds.oauth.accessToken
        const canFetchLiveUsage = hasProfileScope(creds)

        if (canFetchLiveUsage) {
          const cachedData = cachedUsageData || cachedLiveUsageData(liveCache, nowMs)
          const cachedRateLimitedUntilMs = Number(liveCache && liveCache.rateLimitedUntilMs) || 0
          const effectiveRateLimitedUntilMs = Math.max(rateLimitedUntilMs, cachedRateLimitedUntilMs)

          if (nowMs < effectiveRateLimitedUntilMs) {
            // Still within a rate-limit window from a previous probe call — skip the
            // API request entirely and surface the remaining wait time to the user.
            rateLimited = true
            rateLimitedUntilMs = effectiveRateLimitedUntilMs
            retryAfterSeconds = Math.ceil((effectiveRateLimitedUntilMs - nowMs) / 1000)
            data = cachedData
            ctx.host.log.info("usage fetch skipped: rate-limited for " + retryAfterSeconds + "s more")
          } else {
            // Rate-limit window has expired (or was never set).  Check whether we were
            // previously rate-limited so we can bypass the min-interval guard: a short
            // Retry-After (< 5 min) must not be swallowed by the normal poll throttle.
            const wasRateLimited = effectiveRateLimitedUntilMs > 0
            rateLimitedUntilMs = 0

            const cachedLastUsageFetchMs = Number(liveCache && liveCache.lastUsageFetchMs) || 0
            const effectiveLastUsageFetchMs = Math.max(lastUsageFetchMs, cachedLastUsageFetchMs)
            if (cachedData && !wasRateLimited && nowMs - effectiveLastUsageFetchMs < MIN_USAGE_FETCH_INTERVAL_MS) {
              // Polled too recently in normal operation — reuse last cached response.
              lastUsageFetchMs = effectiveLastUsageFetchMs
              data = cachedData
              ctx.host.log.info(
                "usage fetch skipped: last fetch was " +
                Math.round((nowMs - effectiveLastUsageFetchMs) / 1000) + "s ago (min interval " +
                MIN_USAGE_FETCH_INTERVAL_MS / 1000 + "s)"
              )
            } else {
              // Proactively refresh if token is expired or about to expire
              if (needsRefresh(ctx, creds.oauth, nowMs)) {
                ctx.host.log.info("token needs refresh (expired or expiring soon)")
                const refreshed = refreshToken(ctx, creds)
                if (refreshed) {
                  accessToken = refreshed
                } else {
                  ctx.host.log.warn("proactive refresh failed, trying with existing token")
                }
              }

              lastUsageFetchMs = nowMs
              let resp
              let didRefresh = false
              try {
                resp = ctx.util.retryOnceOnAuth({
                  request: (token) => {
                    try {
                      return fetchUsage(ctx, token || accessToken)
                    } catch (e) {
                      ctx.host.log.error("usage request exception: " + String(e))
                      if (didRefresh) {
                        throw "Usage request failed after refresh. Try again."
                      }
                      throw "Usage request failed. Check your connection."
                    }
                  },
                  refresh: () => {
                    ctx.host.log.info("usage returned 401, attempting refresh")
                    didRefresh = true
                    return refreshToken(ctx, creds)
                  },
                })
              } catch (e) {
                if (typeof e === "string") throw e
                ctx.host.log.error("usage request failed: " + String(e))
                throw "Usage request failed. Check your connection."
              }

              if (ctx.util.isAuthStatus(resp.status)) {
                ctx.host.log.error("usage returned auth error after all retries: status=" + resp.status)
                throw "Token expired. Run `claude` to log in again."
              }

              const responseData = ctx.util.tryParseJson(resp.bodyText)
              const inBandRateLimit = resp.status >= 200 && resp.status < 300
                && responseData && responseData.error && responseData.error.type === "rate_limit_error"
              if (resp.status === 429 || inBandRateLimit) {
                rateLimited = true
                retryAfterSeconds = parseRetryAfterSeconds(resp.headers)
                const backoffMs = retryAfterSeconds !== null
                  ? retryAfterSeconds * 1000
                  : DEFAULT_RATE_LIMIT_BACKOFF_MS
                rateLimitedUntilMs = nowMs + backoffMs
                data = cachedData
                writeLiveUsageCache(ctx, {
                  rateLimitedUntilMs: rateLimitedUntilMs,
                  lastUsageFetchMs: nowMs,
                  usageData: data,
                  usageFetchedAtMs: Number(liveCache && liveCache.usageFetchedAtMs) || null,
                  lastRateLimitedAtMs: nowMs,
                })
                ctx.host.log.warn(
                  "usage rate limited (429), backing off for " +
                  Math.round(backoffMs / 1000) + "s"
                )
              } else if (resp.status < 200 || resp.status >= 300) {
                ctx.host.log.error("usage returned error: status=" + resp.status)
                throw "Usage request failed (HTTP " + String(resp.status) + "). Try again later."
              } else {
                ctx.host.log.info("usage fetch succeeded")
                data = responseData
                const validLines = []
                if (data && typeof data === "object") addUsageWindowLines(ctx, data, validLines)
                if (!validLines.length) {
                  throw "Usage response invalid. Try again later."
                }
                cachedUsageData = data
                rateLimitedUntilMs = 0
                writeLiveUsageCache(ctx, {
                  rateLimitedUntilMs: 0,
                  lastUsageFetchMs: nowMs,
                  usageData: data,
                  usageSource: "oauth",
                  usageFetchedAtMs: nowMs,
                  lastRateLimitedAtMs: null,
                })
                plan = livePlanLabel(ctx, creds) || plan
              }
            } // end fetch else-branch
          }
        } else {
          ctx.host.log.info("skipping live usage fetch for inference-only token")
        }
      } else if (sessionKey) {
        // ── Web mode ─────────────────────────────────────────────────────────
        const webResult = loadWebUsageData(ctx, sessionKey, nowMs)
        data = webResult.data
        quotaSource = "web"
        if (webResult.plan) {
          plan = webResult.plan
        }
      } else {
        ctx.host.log.info("auto mode using available Claude usage history")
      }
    } catch (primaryError) {
      const cooldownUntil = Math.max(rateLimitedUntilMs, Number(liveCache && liveCache.rateLimitedUntilMs) || 0)
      const fallback = wantsAuto && nowMs >= cooldownUntil &&
        (readNativeQuota(ctx, creds, false) || readNativeQuota(ctx, creds, true))
      if (!fallback) throw primaryError
      data = fallback.data
      quotaSource = fallback.source
      quotaFetchedAtMs = fallback.fetchedAtMs
      rateLimited = false
      retryAfterSeconds = null
    }

    if (rateLimited && wantsAuto && sessionKey) {
      try {
        ctx.host.log.info("OAuth usage rate limited; trying Claude web fallback")
        const webResult = loadWebUsageData(ctx, sessionKey, nowMs)
        if (webResult.data) {
          data = webResult.data
          quotaSource = "web"
          rateLimited = false
          retryAfterSeconds = null
          if (webResult.plan) {
            plan = webResult.plan
          }
        }
      } catch (e) {
        ctx.host.log.warn("Claude web fallback failed after OAuth rate limit: " + String(e))
      }
    }

    // ── Render usage windows ─────────────────────────────────────────────────
    if (data) {
      addUsageWindowLines(ctx, data, lines, plan)
    }

    // ── Token and cost history ───────────────────────────────────────────────
    let attachedUsageDaily = false
    if (!wantsLocal && adminApiKey && (wantsAuto || wantsApi)) {
      try {
        const adminDaily = fetchClaudeAdminUsage(ctx, adminApiKey)
        const summary = summarizeUsageDaily(adminDaily)
        if (summary.hasCost || summary.tokens > 0) {
          lines.push(ctx.line.text({
            label: "API Spend",
            value: summary.hasCost ? "$" + summary.costUSD.toFixed(2) : "$0.00",
          }))
        }
        attachedUsageDaily = appendUsageDailyLines(
          lines,
          ctx,
          adminDaily,
          "Claude Admin API organization usage."
        )
        persistUsageDaily(ctx, adminDaily, "Claude", "admin_billing")
      } catch (e) {
        const message = e && e.message ? e.message : String(e)
        if (wantsApi) throw message
        ctx.host.log.warn("Claude Admin API usage failed: " + message)
      }
    }

    if (!attachedUsageDaily && !wantsApi) {
      try {
        const usageResult = queryTokenUsage(ctx, homePath)
        if (usageResult.status === "ok") {
          const usage = usageResult.data
          const first = lines.length
          appendUsageDailyLines(lines, ctx, usage.daily, "Estimated from local Claude logs at API rates.")
          for (const line of lines.slice(first)) line.estimated = true
          // The host already saves its own summary as higher-priority history.
          if (!usageResult.native) persistUsageDaily(ctx, usage.daily, "Claude")
        }
      } catch (e) {
        ctx.host.log.warn("local Claude token usage failed: " + String(e))
      }
    }

    if (rateLimited) {
      const retryText = retryAfterSeconds !== null
        ? fmtRateLimitMinutes(retryAfterSeconds)
        : null
      const waitText = retryText
        ? "Usage updates paused; retry in ~" + retryText
        : "Usage updates temporarily unavailable"
      lines.unshift(ctx.line.badge({ label: "Status", text: waitText, color: "#f59e0b" }))
      const noteText = "Anthropic limited usage checks, not your message allowance." + (data ? " Showing the last successful reading." : "")
      lines.push(ctx.line.text({ label: "Note", value: noteText }))
    } else if (lines.length === 0) {
      if (noLiveCredentials && wantsAuto) throw "Not logged in and no local Claude usage found. Run `claude` to authenticate."
      lines.push(ctx.line.badge({ label: "Status", text: "No usage data", color: "#a3a3a3" }))
    }

    const finalCache = readLiveUsageCache(ctx)
    if (data && quotaSource === "web") useAccount(ctx, finalCache && finalCache.webAccountKey)
    else if (data || hasOAuth && hasProfileScope(creds)) {
      useAccount(ctx, profileAccountKey(ctx, creds) || finalCache && finalCache.accountKey)
    }
    const fetchedAt = data && ctx.util.toIso(quotaFetchedAtMs || finalCache && finalCache.usageFetchedAtMs)
    return { plan: plan, lines: lines, fetchedAt: fetchedAt || ctx.nowIso,
      state: rateLimited ? "failed" : lines.length ? "ready" : "no-data",
      source: data ? (rateLimited ? "cached" : quotaSource) : wantsApi ? "api" : "local" }
  }

  // _resetState is a testing hook — resets module-scope rate-limit state between tests.
  // The production host never calls this.
  function _resetState() {
    rateLimitedUntilMs = 0
    lastUsageFetchMs = 0
    cachedUsageData = null
    lastWebUsageFetchMs = 0
    cachedWebUsageData = null
  }

  globalThis.__openusage_plugin = { id: "claude", probe, _resetState }
})()
