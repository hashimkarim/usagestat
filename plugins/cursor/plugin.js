(function () {
  const KEYCHAIN_ACCESS_TOKEN_SERVICE = "cursor-access-token"
  const KEYCHAIN_REFRESH_TOKEN_SERVICE = "cursor-refresh-token"
  const BASE_URL = "https://api2.cursor.sh"
  const USAGE_URL = BASE_URL + "/aiserver.v1.DashboardService/GetCurrentPeriodUsage"
  const GROK_BOT_USAGE_URL = BASE_URL + "/aiserver.v1.DashboardService/GetSandUsageStatus"
  const PLAN_URL = BASE_URL + "/aiserver.v1.DashboardService/GetPlanInfo"
  const REFRESH_URL = BASE_URL + "/oauth/token"
  const CREDITS_URL = BASE_URL + "/aiserver.v1.DashboardService/GetCreditGrantsBalance"
  const USAGE_LIMIT_GRANTS_URL =
    BASE_URL + "/aiserver.v1.DashboardService/GetUsageLimitStatusAndActiveGrants"
  const REST_USAGE_URL = "https://cursor.com/api/usage"
  const STRIPE_URL = "https://cursor.com/api/auth/stripe"
  const COMPLAT_CREDIT_BALANCE_URL = BASE_URL + "/aiserver.v1.DashboardService/GetComplatCreditBalance"
  const USAGE_STATUS_URL = "https://cursor.com/api/dashboard/v2/usage-status?scope=user"
  const CLIENT_ID = "KbZUR41cY7W6zRSdpSUJ7I7mLYBKOCmB"
  /** Must match `buildDevMockProviderCredentials` when `VITE_PROVIDER_ACCOUNT_DEV_MOCK` is enabled. */
  const CROSSUSAGE_DEV_MOCK_ACCESS = "crossusage-dev-mock-access-token"
  const CROSSUSAGE_DEV_MOCK_REFRESH = "crossusage-dev-mock-refresh-token"
  const CROSSUSAGE_DEV_MOCK_SESSION_PREFIX = "crossusage-dev-mock-session:"
  const REFRESH_BUFFER_MS = 5 * 60 * 1000 // refresh 5 minutes before expiration
  const LOGIN_HINT = "Sign in via Cursor app or run `agent login`."
  /** Connect RPC (api2.cursor.sh) — short product UA. */
  const CONNECT_CLIENT_USER_AGENT = "Cursor/1.0.0"
  /** cursor.com web dashboard style (some endpoints reject non-browser UAs). */
  const CURSOR_WEB_USER_AGENT =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
  const CONNECT_USAGE_FALLBACK_FAILED_MSG =
    "Cursor Connect API rejected usage (HTTP 400/403), and cursor.com/api/usage had no usable data " +
    "(no request limits or plan usage). Open Cursor, sign in again, update the app, then retry. " +
    LOGIN_HINT

  function extractConnectUsageErrorDetail(ctx, bodyText) {
    var j = ctx.util.tryParseJson(bodyText)
    if (!j || typeof j !== "object") return null
    if (typeof j.message === "string" && j.message.length > 0 && j.message !== "Error") {
      return j.message.trim()
    }
    if (Array.isArray(j.details)) {
      for (var i = 0; i < j.details.length; i++) {
        var d = j.details[i]
        if (!d || typeof d !== "object") continue
        if (d.debug && d.debug.details && typeof d.debug.details.detail === "string") {
          return d.debug.details.detail.trim()
        }
        if (d.debug && typeof d.debug.detail === "string") return d.debug.detail.trim()
      }
    }
    return null
  }

  function buildConnectFallbackFailedMessage(connectDetail) {
    if (
      connectDetail &&
      String(connectDetail).indexOf("Usage summary is not enabled") >= 0
    ) {
      return (
        "Cursor reports \"Usage summary is not enabled\" for this account (GetCurrentPeriodUsage is gated off). " +
        "usagestat tried alternate APIs and cursor.com; check usage in the Cursor app (Settings → Account). " +
        LOGIN_HINT
      )
    }
    return CONNECT_USAGE_FALLBACK_FAILED_MSG
  }

  /**
   * Map undocumented GetUsageLimitStatusAndActiveGrants JSON toward GetCurrentPeriodUsage shape.
   */
  function normalizeLimitGrantsToUsageShape(raw) {
    if (!raw || typeof raw !== "object") return null
    var u = raw
    if (u.data && typeof u.data === "object") u = u.data
    if (u.result && typeof u.result === "object" && !u.planUsage && u.result.planUsage) {
      u = u.result
    }
    if (u.usage && typeof u.usage === "object") {
      if (u.usage.planUsage && !u.planUsage) {
        u = Object.assign({}, u.usage, { planUsage: u.usage.planUsage })
      } else if (!u.planUsage) {
        u = u.usage
      }
    }
    if (u.planUsage && typeof u.planUsage === "object") {
      coerceUsageNumbers(u)
      return u
    }
    if (u.limitStatus && typeof u.limitStatus === "object") {
      var ls = u.limitStatus
      var pu = {}
      if (ls.limit != null) pu.limit = ls.limit
      if (ls.remaining != null) pu.remaining = ls.remaining
      if (ls.totalSpend != null) pu.totalSpend = ls.totalSpend
      if (ls.totalPercentUsed != null) pu.totalPercentUsed = ls.totalPercentUsed
      if (Object.keys(pu).length > 0) {
        return { enabled: true, planUsage: pu }
      }
    }
    var pct = readFiniteNumber(u.totalPercentUsed)
    if (Number.isFinite(pct)) {
      return { enabled: true, planUsage: { totalPercentUsed: pct } }
    }
    return null
  }

  const CURSOR_STATE_DB_REL = "Cursor/User/globalStorage/state.vscdb"
  const CURSOR_NIGHTLY_STATE_DB_REL = "Cursor Nightly/User/globalStorage/state.vscdb"

  function cursorBaseProviderId(ctx) {
    if (ctx.account && ctx.account.baseProviderId) {
      return String(ctx.account.baseProviderId)
    }
    return globalThis.__OPENUSAGE_PLUGIN_REGISTRATION_ID__ || "cursor"
  }

  function getCursorDbPath(ctx) {
    if (ctx.host.cursorPaths && typeof ctx.host.cursorPaths.resolveStateDb === "function") {
      // The native resolver owns explicit profile selection, including missing
      // overrides. Do not undo it by searching another installation.
      return ctx.host.cursorPaths.resolveStateDb() || null
    }
    var rel = cursorBaseProviderId(ctx) === "cursor-nightly" ? CURSOR_NIGHTLY_STATE_DB_REL : CURSOR_STATE_DB_REL
    return ctx.host.fs.firstExistingAppSupport(rel) || null
  }

  function sharedCredentialsAllowed(ctx) {
    if (cursorBaseProviderId(ctx) === "cursor-nightly") return false
    return !ctx.host.cursorPaths || ctx.host.cursorPaths.sharedCredentialsAllowed !== false
  }

  function readStateValue(ctx, key) {
    try {
      const dbPath = getCursorDbPath(ctx)
      if (!dbPath) return null
      const sql =
        "SELECT value FROM ItemTable WHERE key = '" + key + "' LIMIT 1;"
      const json = ctx.host.sqlite.query(dbPath, sql)
      const rows = ctx.util.tryParseJson(json)
      if (!Array.isArray(rows)) {
        throw new Error("sqlite returned invalid json")
      }
      if (rows.length > 0 && rows[0].value) {
        return rows[0].value
      }
    } catch (e) {
      ctx.host.log.warn("sqlite read failed for " + key + ": " + String(e))
    }
    return null
  }

  function writeStateValue(ctx, key, value) {
    try {
      const dbPath = getCursorDbPath(ctx)
      // Escape single quotes in value for SQL
      const escaped = String(value).replace(/'/g, "''")
      const sql =
        "INSERT OR REPLACE INTO ItemTable (key, value) VALUES ('" +
        key +
        "', '" +
        escaped +
        "');"
      ctx.host.sqlite.exec(dbPath, sql)
      return true
    } catch (e) {
      ctx.host.log.warn("sqlite write failed for " + key + ": " + String(e))
      return false
    }
  }

  function readKeychainValue(ctx, service) {
    if (!ctx.host.keychain || typeof ctx.host.keychain.readGenericPassword !== "function") {
      return null
    }
    try {
      const value = ctx.host.keychain.readGenericPassword(service)
      if (typeof value !== "string") return null
      const trimmed = value.trim()
      return trimmed || null
    } catch (e) {
      ctx.host.log.info("keychain read failed for " + service + ": " + String(e))
      return null
    }
  }

  function writeKeychainValue(ctx, service, value) {
    if (!ctx.host.keychain || typeof ctx.host.keychain.writeGenericPassword !== "function") {
      ctx.host.log.warn("keychain write unsupported")
      return false
    }
    try {
      ctx.host.keychain.writeGenericPassword(service, String(value))
      return true
    } catch (e) {
      ctx.host.log.warn("keychain write failed for " + service + ": " + String(e))
      return false
    }
  }

  function loadAuthState(ctx) {
    const injected = readInjectedCredential(ctx)
    if (injected) return injected

    const usable = value => typeof value === "string" && value.trim() && !value.trim().startsWith("cursor-safe-storage:") ? value.trim() : null
    const sqliteAccessToken = usable(readStateValue(ctx, "cursorAuth/accessToken"))
    const sqliteRefreshToken = usable(readStateValue(ctx, "cursorAuth/refreshToken"))
    if (sqliteAccessToken || sqliteRefreshToken) {
      return { accessToken: sqliteAccessToken, refreshToken: sqliteRefreshToken, source: "sqlite" }
    }
    // Generic CLI keychain targets are shared, not tied to an IDE variant.
    // They cannot represent Nightly or an explicitly selected database profile.
    const keychainAccessToken = sharedCredentialsAllowed(ctx) ? usable(readKeychainValue(ctx, KEYCHAIN_ACCESS_TOKEN_SERVICE)) : null
    const keychainRefreshToken = sharedCredentialsAllowed(ctx) ? usable(readKeychainValue(ctx, KEYCHAIN_REFRESH_TOKEN_SERVICE)) : null

    if (keychainAccessToken || keychainRefreshToken) {
      return {
        accessToken: keychainAccessToken,
        refreshToken: keychainRefreshToken,
        source: "keychain",
      }
    }

    if (sharedCredentialsAllowed(ctx) && (!ctx.provider?.instanceId || ctx.provider.instanceId === "cursor") && ctx.host.cursorPaths?.readCliAuth) {
      try {
        const cli = ctx.util.tryParseJson(ctx.host.cursorPaths.readCliAuth())
        if (cli && (usable(cli.accessToken) || usable(cli.refreshToken)))
          return {accessToken:usable(cli.accessToken),refreshToken:usable(cli.refreshToken),source:"cli-file"}
      } catch (_) {}
    }
    return {
      accessToken: null,
      refreshToken: null,
      source: null,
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
      if (accessToken.startsWith("cursor-safe-storage:") || refreshToken.startsWith("cursor-safe-storage:"))
        throw {code:"credential-malformed",message:"Cursor safe-storage values are encrypted, not provider access tokens."}
      if (!accessToken && !refreshToken) return null
      return {
        accessToken: accessToken || null,
        refreshToken: refreshToken || null,
        source: "provider-account",
      }
    } catch (e) {
      if (e && e.code) throw e
      ctx.host.log.warn("provider account credential read failed: " + String(e))
      return null
    }
  }

  function isCrossusageDevMockCredential(accessToken, refreshToken) {
    const at = accessToken ? String(accessToken).trim() : ""
    const rt = refreshToken ? String(refreshToken).trim() : ""
    if (at === CROSSUSAGE_DEV_MOCK_ACCESS) return true
    if (rt === CROSSUSAGE_DEV_MOCK_REFRESH) return true
    if (at.indexOf(CROSSUSAGE_DEV_MOCK_SESSION_PREFIX) === 0) return true
    return false
  }

  function buildCrossusageDevMockProbeOutput(ctx) {
    ctx.host.log.info("crossusage dev mock: skipping Cursor API (no network)")
    // Labels must match plugin.json manifest lines so tray + overview filters never go empty.
    return {
      plan: "Dev mock",
      lines: [
        ctx.line.text({
          label: "Data source",
          value: "Mock (CrossUsage dev)",
          subtitle: "Placeholder tokens from Settings; api2.cursor.sh is not called.",
        }),
        ctx.line.progress({
          label: "Total usage",
          used: 35,
          limit: 100,
          format: { kind: "percent" },
        }),
        ctx.line.progress({
          label: "Credits",
          used: 250,
          limit: 1000,
          format: { kind: "dollars" },
        }),
        ctx.line.progress({
          label: "Requests",
          used: 42,
          limit: 1000,
          format: { kind: "count", suffix: " req" },
        }),
        ctx.line.progress({
          label: "Cursor Models",
          used: 18,
          limit: 100,
          format: { kind: "percent" },
        }),
        ctx.line.progress({
          label: "Other Models",
          used: 7,
          limit: 50,
          format: { kind: "percent" },
        }),
        ctx.line.progress({
          label: "On-demand",
          used: 1,
          limit: 10,
          format: { kind: "percent" },
        }),
      ],
    }
  }

  function getTokenSubject(ctx, token) {
    if (!token) return null
    const payload = ctx.jwt.decodePayload(token)
    if (!payload || typeof payload.sub !== "string") return null
    const subject = payload.sub.trim()
    return subject || null
  }

  function persistAccessToken(ctx, source, accessToken) {
    if (source === "cli-file") return false // The Cursor CLI owns its credential file.
    if (source === "provider-account") {
      try {
        if (ctx.host.credentials && typeof ctx.host.credentials.update === "function") {
          const update = { accessToken: accessToken || null }
          ctx.host.credentials.update(JSON.stringify(update))
          return true
        }
      } catch (e) {
        ctx.host.log.warn("provider account credential update failed: " + String(e))
      }
      return false
    }
    if (source === "keychain") {
      return writeKeychainValue(ctx, KEYCHAIN_ACCESS_TOKEN_SERVICE, accessToken)
    }
    return writeStateValue(ctx, "cursorAuth/accessToken", accessToken)
  }

  function getTokenExpiration(ctx, token) {
    const payload = ctx.jwt.decodePayload(token)
    if (!payload || typeof payload.exp !== "number") return null
    return payload.exp * 1000 // Convert to milliseconds
  }

  function needsRefresh(ctx, accessToken, nowMs) {
    if (!accessToken) return true
    const expiresAt = getTokenExpiration(ctx, accessToken)
    return ctx.util.needsRefreshByExpiry({
      nowMs,
      expiresAtMs: expiresAt,
      bufferMs: REFRESH_BUFFER_MS,
    })
  }

  function refreshToken(ctx, refreshTokenValue, source) {
    if (!refreshTokenValue) {
      ctx.host.log.warn("refresh skipped: no refresh token")
      return null
    }

    ctx.host.log.info("attempting token refresh")
    try {
      const resp = ctx.util.request({
        method: "POST",
        url: REFRESH_URL,
        headers: { "Content-Type": "application/json" },
        bodyText: JSON.stringify({
          grant_type: "refresh_token",
          client_id: CLIENT_ID,
          refresh_token: refreshTokenValue,
        }),
        timeoutMs: 15000,
      })

      if (resp.status === 400 || resp.status === 401) {
        let errorInfo = null
        errorInfo = ctx.util.tryParseJson(resp.bodyText)
        const shouldLogout = errorInfo && errorInfo.shouldLogout === true
        ctx.host.log.error("refresh failed: status=" + resp.status + " shouldLogout=" + shouldLogout)
        if (shouldLogout) {
          throw "Session expired. " + LOGIN_HINT
        }
        throw "Token expired. " + LOGIN_HINT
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

      // Check if server wants us to logout
      if (body.shouldLogout === true) {
        ctx.host.log.error("refresh response indicates shouldLogout=true")
        throw "Session expired. " + LOGIN_HINT
      }

      const newAccessToken = body.access_token
      if (!newAccessToken) {
        ctx.host.log.warn("refresh response missing access_token")
        return null
      }

      // Persist updated access token to source where auth was loaded from.
      persistAccessToken(ctx, source, newAccessToken)
      ctx.host.log.info("refresh succeeded, token persisted")

      // Note: Cursor refresh returns access_token which is used as both
      // access and refresh token in some flows
      return newAccessToken
    } catch (e) {
      if (typeof e === "string") throw e
      ctx.host.log.error("refresh exception: " + String(e))
      return null
    }
  }

  function connectPost(ctx, url, token, timeoutMs) {
    return ctx.util.request({
      method: "POST",
      url: url,
      headers: {
        Authorization: "Bearer " + token,
        "Content-Type": "application/json",
        "Connect-Protocol-Version": "1",
        Accept: "application/json",
        "User-Agent": CONNECT_CLIENT_USER_AGENT,
      },
      bodyText: "{}",
      timeoutMs: timeoutMs || 10000,
    })
  }

  /** Auth0-style `sub` is often `provider|opaqueId`; use last segment so `a|b|c` maps to `c`. */
  function userIdFromJwtSub(sub) {
    if (!sub || typeof sub !== "string") return null
    var parts = String(sub).trim().split("|")
    if (parts.length >= 2) {
      var last = parts[parts.length - 1]
      return last ? last.trim() : parts[0].trim()
    }
    return parts[0] ? parts[0].trim() : null
  }

  function buildSessionToken(ctx, accessToken) {
    var payload = ctx.jwt.decodePayload(accessToken)
    if (!payload || !payload.sub) return null
    var userId = userIdFromJwtSub(payload.sub)
    if (!userId) return null
    return { userId: userId, sessionToken: userId + "%3A%3A" + accessToken }
  }

  function coerceNumericField(obj, key) {
    if (!obj || typeof obj !== "object") return
    var v = obj[key]
    if (typeof v === "string" && v.trim() !== "") {
      var n = parseFloat(v)
      if (Number.isFinite(n)) obj[key] = n
    }
  }

  function coercePlanUsageObject(pu) {
    if (!pu || typeof pu !== "object") return
    var keys = [
      "limit",
      "remaining",
      "totalSpend",
      "includedSpend",
      "bonusSpend",
      "totalPercentUsed",
      "autoPercentUsed",
      "apiPercentUsed",
    ]
    for (var i = 0; i < keys.length; i++) {
      coerceNumericField(pu, keys[i])
    }
  }

  function coerceUsageNumbers(u) {
    if (!u || typeof u !== "object") return
    coerceNumericField(u, "billingCycleStart")
    coerceNumericField(u, "billingCycleEnd")
    if (u.planUsage) coercePlanUsageObject(u.planUsage)
    if (u.spendLimitUsage && typeof u.spendLimitUsage === "object") {
      var su = u.spendLimitUsage
      coerceNumericField(su, "individualLimit")
      coerceNumericField(su, "individualUsed")
      coerceNumericField(su, "individualRemaining")
      coerceNumericField(su, "pooledLimit")
      coerceNumericField(su, "pooledUsed")
      coerceNumericField(su, "pooledRemaining")
    }
  }

  /** Unwrap `{ data: ... }` / `{ usage: ... }` and coerce numeric strings from the dashboard API. */
  function normalizeRestUsagePayload(raw) {
    if (!raw || typeof raw !== "object") return null
    var u = raw
    if (u.data && typeof u.data === "object") u = u.data
    if (u.result && typeof u.result === "object" && !u.planUsage && u.result.planUsage) {
      u = u.result
    } else if (u.usage && typeof u.usage === "object" && !u.planUsage && u.usage.planUsage) {
      u = u.usage
    }
    coerceUsageNumbers(u)
    return u
  }

  function restUsageLooksPromising(u) {
    if (!u || typeof u !== "object") return false
    var g4 = u["gpt-4"]
    if (g4 && typeof g4.maxRequestUsage === "number" && g4.maxRequestUsage > 0) return true
    if (isConnectUsageRestShape(u)) return true
    return false
  }

  function fetchRequestBasedUsage(ctx, accessToken) {
    var session = buildSessionToken(ctx, accessToken)
    if (!session) {
      ctx.host.log.warn("request-based: cannot build session token")
      return null
    }
    var commonHeaders = {
      Authorization: "Bearer " + accessToken,
      Cookie: "WorkosCursorSessionToken=" + session.sessionToken,
      Accept: "application/json",
      Origin: "https://cursor.com",
      Referer: "https://cursor.com/dashboard",
      "User-Agent": CURSOR_WEB_USER_AGENT,
    }
    var urls = [
      REST_USAGE_URL + "?user=" + encodeURIComponent(session.userId),
      REST_USAGE_URL,
    ]
    var fallback = null
    for (var i = 0; i < urls.length; i++) {
      try {
        var resp = ctx.util.request({
          method: "GET",
          url: urls[i],
          headers: commonHeaders,
          timeoutMs: 15000,
        })
        if (resp.status < 200 || resp.status >= 300) {
          ctx.host.log.warn(
            "request-based usage returned status=" + resp.status + " url=" + urls[i]
          )
          continue
        }
        var parsed = ctx.util.tryParseJson(resp.bodyText)
        var norm = normalizeRestUsagePayload(parsed)
        if (norm && restUsageLooksPromising(norm)) {
          return norm
        }
        if (norm && !fallback) fallback = norm
      } catch (e) {
        ctx.host.log.warn("request-based usage fetch failed: " + String(e))
      }
    }
    return fallback
  }

  function fetchStripePayload(ctx, accessToken) {
    var session = buildSessionToken(ctx, accessToken)
    if (!session) {
      ctx.host.log.warn("stripe: cannot build session token")
      return null
    }
    try {
      var resp = ctx.util.request({
        method: "GET",
        url: STRIPE_URL,
        headers: {
          Authorization: "Bearer " + accessToken,
          Cookie: "WorkosCursorSessionToken=" + session.sessionToken,
          Accept: "application/json",
          Origin: "https://cursor.com",
          Referer: "https://cursor.com/dashboard",
          "User-Agent": CURSOR_WEB_USER_AGENT,
        },
        timeoutMs: 10000,
      })
      if (resp.status < 200 || resp.status >= 300) {
        ctx.host.log.warn("stripe payload returned status=" + resp.status)
        return null
      }
      return ctx.util.tryParseJson(resp.bodyText)
    } catch (e) {
      ctx.host.log.warn("stripe payload fetch failed: " + String(e))
      return null
    }
  }

  function fetchStripeBalance(ctx, accessToken) {
    var stripe = fetchStripePayload(ctx, accessToken)
    if (!stripe) return null
    var customerBalanceCents = Number(stripe.customerBalance)
    if (!Number.isFinite(customerBalanceCents)) return null
    // Stripe stores customer credits as a negative balance.
    return customerBalanceCents < 0 ? Math.abs(customerBalanceCents) : 0
  }

  function buildPartialStripeSubscriptionResult(ctx, accessToken, connectDetail) {
    var stripe = fetchStripePayload(ctx, accessToken)
    if (!stripe || typeof stripe !== "object") return null
    var mt = stripe.membershipType
    var ss = stripe.subscriptionStatus
    if (!mt && !ss) return null
    var tier = typeof mt === "string" ? mt : "unknown"
    var sub = typeof ss === "string" ? ss : "unknown"
    var msg = "Plan: " + tier + ", subscription: " + sub + ". "
    if (connectDetail && String(connectDetail).indexOf("Usage summary is not enabled") >= 0) {
      msg +=
        "Cursor does not expose usage summary for this account via API. Open Cursor → Settings → Account to see usage."
    } else {
      msg += "Usage meters unavailable from API; open Cursor → Account / Usage."
    }
    return {
      plan: null,
      lines: [
        ctx.line.text({
          label: "Account",
          value: msg,
        }),
      ],
    }
  }

  function readFiniteNumber(v) {
    if (typeof v === "number" && Number.isFinite(v)) return v
    if (typeof v === "string" && v.trim() !== "") {
      var n = parseFloat(v)
      if (Number.isFinite(n)) return n
    }
    return NaN
  }

  function getConnectUsageMetricFlags(usage) {
    const hasPlanUsage = !!usage.planUsage
    const pu = usage.planUsage
    const limitN = hasPlanUsage ? readFiniteNumber(pu.limit) : NaN
    const pctN = hasPlanUsage ? readFiniteNumber(pu.totalPercentUsed) : NaN
    const hasPlanUsageLimit = hasPlanUsage && Number.isFinite(limitN)
    const planUsageLimitMissing = hasPlanUsage && !hasPlanUsageLimit
    const hasTotalUsagePercent = hasPlanUsage && Number.isFinite(pctN)
    const auto = hasPlanUsage && typeof pu.autoPercentUsed === "number" ? pu.autoPercentUsed : NaN
    const api = hasPlanUsage && typeof pu.apiPercentUsed === "number" ? pu.apiPercentUsed : NaN
    const reportedSpend = hasPlanUsage ? readFiniteNumber(pu.totalSpend) : NaN
    const remaining = hasPlanUsage ? readFiniteNumber(pu.remaining) : NaN
    const spent = Number.isFinite(reportedSpend) ? reportedSpend
      : (Number.isFinite(limitN) ? limitN - (Number.isFinite(remaining) ? remaining : limitN) : 0)
    // Legacy Teams reports zero pool placeholders beside positive dollar spend.
    const hasModelPools = Number.isFinite(auto) && auto >= 0 && Number.isFinite(api) && api >= 0 &&
      (auto > 0 || api > 0 || spent === 0)
    return {
      hasPlanUsage: hasPlanUsage,
      hasPlanUsageLimit: hasPlanUsageLimit,
      planUsageLimitMissing: planUsageLimitMissing && !hasModelPools,
      hasTotalUsagePercent: hasTotalUsagePercent,
      hasModelPools: hasModelPools,
      pu: pu,
    }
  }

  /**
   * Build plan label + progress lines from a Connect-shaped usage object (same JSON as
   * GetCurrentPeriodUsage). Returns null when a team account needs the legacy request-based REST path.
   */
  function buildPlanAndLinesFromConnectStyleUsage(ctx, usage, planName, options) {
    options = options || {}
    const unified = options.unified || null
    const creditGrants = options.creditGrants
    const stripeBalanceCents = options.stripeBalanceCents || 0

    coerceUsageNumbers(usage)

    if (usage.enabled === false || !usage.planUsage) {
      throw "No active Cursor subscription."
    }

    const normalizedPlanName = typeof planName === "string"
      ? planName.toLowerCase()
      : ""

    const flags = getConnectUsageMetricFlags(usage)
    const hasPlanUsageLimit = flags.hasPlanUsageLimit
    const hasTotalUsagePercent = flags.hasTotalUsagePercent
    const pu = flags.pu

    if (!hasPlanUsageLimit && !hasTotalUsagePercent && !flags.hasModelPools) {
      throw "Total usage limit missing from API response."
    }

    let plan = null
    if (planName) {
      const planLabel = ctx.fmt.planLabel(planName)
      if (planLabel) {
        plan = planLabel
      }
    }

    const lines = []

    const hasCreditGrants = creditGrants && creditGrants.hasCreditGrants === true
    const grantTotalCents = hasCreditGrants ? parseInt(creditGrants.totalCents, 10) : 0
    const grantUsedCents = hasCreditGrants ? parseInt(creditGrants.usedCents, 10) : 0
    const hasValidGrantData = hasCreditGrants &&
      grantTotalCents > 0 &&
      !isNaN(grantTotalCents) &&
      !isNaN(grantUsedCents)
    const combinedTotalCents = (hasValidGrantData ? grantTotalCents : 0) + stripeBalanceCents

    if (unified) {
      appendUnifiedCredits(ctx, unified.creditBalance, lines)
    } else if (combinedTotalCents > 0) {
      lines.push(ctx.line.progress({
        label: "Credits",
        used: ctx.fmt.dollars(hasValidGrantData ? grantUsedCents : 0),
        limit: ctx.fmt.dollars(combinedTotalCents),
        format: { kind: "dollars" },
      }))
    }

    const planUsed = hasPlanUsageLimit
      ? (typeof pu.totalSpend === "number"
        ? pu.totalSpend
        : pu.limit - (pu.remaining ?? 0))
      : 0
    const computedPercentUsed = hasPlanUsageLimit && pu.limit > 0
      ? (planUsed / pu.limit) * 100
      : 0
    const totalUsagePercent = hasTotalUsagePercent
      ? pu.totalPercentUsed
      : computedPercentUsed

    var billingPeriodMs = 30 * 24 * 60 * 60 * 1000
    var cycleStart = Number(usage.billingCycleStart)
    var cycleEnd = Number(usage.billingCycleEnd)
    if (Number.isFinite(cycleStart) && Number.isFinite(cycleEnd) && cycleEnd > cycleStart) {
      billingPeriodMs = cycleEnd - cycleStart
    }

    const su = usage.spendLimitUsage
    const isTeamAccount = (
      normalizedPlanName === "team" ||
      (su && su.limitType === "team") ||
      (su && typeof su.pooledLimit === "number" && su.pooledLimit > 0)
    )

    if (isTeamAccount && flags.hasModelPools) {
      // A combined percentage cannot be reconstructed from independent pools.
      if (hasTotalUsagePercent) lines.push(ctx.line.progress({
        label: "Total usage", used: pu.totalPercentUsed, limit: 100,
        format: { kind: "percent" }, resetsAt: ctx.util.toIso(usage.billingCycleEnd),
        periodDurationMs: billingPeriodMs,
      }))
    } else if (isTeamAccount) {
      if (!hasPlanUsageLimit) {
        return null
      }
      lines.push(ctx.line.progress({
        label: "Total usage",
        used: ctx.fmt.dollars(planUsed),
        limit: ctx.fmt.dollars(pu.limit),
        format: { kind: "dollars" },
        resetsAt: ctx.util.toIso(usage.billingCycleEnd),
        periodDurationMs: billingPeriodMs,
      }))

      if (typeof pu.bonusSpend === "number" && pu.bonusSpend > 0) {
        lines.push(ctx.line.text({ label: "Bonus spend", value: "$" + String(ctx.fmt.dollars(pu.bonusSpend)) }))
      }
    } else {
      lines.push(ctx.line.progress({
        label: "Total usage",
        used: totalUsagePercent,
        limit: 100,
        format: { kind: "percent" },
        resetsAt: ctx.util.toIso(usage.billingCycleEnd),
        periodDurationMs: billingPeriodMs,
      }))
    }

    const showModelPools = !(isTeamAccount && !flags.hasModelPools && pu.autoPercentUsed === 0 && pu.apiPercentUsed === 0)
    if (showModelPools && typeof pu.autoPercentUsed === "number" && Number.isFinite(pu.autoPercentUsed) && pu.autoPercentUsed >= 0) {
      lines.push(ctx.line.progress({
        label: "Cursor Models",
        used: pu.autoPercentUsed,
        limit: 100,
        format: { kind: "percent" },
        resetsAt: ctx.util.toIso(usage.billingCycleEnd),
        periodDurationMs: billingPeriodMs,
      }))
    }

    if (showModelPools && typeof pu.apiPercentUsed === "number" && Number.isFinite(pu.apiPercentUsed) && pu.apiPercentUsed >= 0) {
      lines.push(ctx.line.progress({
        label: "Other Models",
        used: pu.apiPercentUsed,
        limit: 100,
        format: { kind: "percent" },
        resetsAt: ctx.util.toIso(usage.billingCycleEnd),
        periodDurationMs: billingPeriodMs,
      }))
    }

    if (unified) {
      appendUnifiedOnDemand(ctx, unified.usageStatus, lines)
    } else if (su) {
      const individualLimit = readFiniteNumber(su.individualLimit)
      const pooledLimit = readFiniteNumber(su.pooledLimit)
      const reported = function (fields) {
        var values = []
        for (var i = 0; i < fields.length; i++) {
          var value = readFiniteNumber(su[fields[i]])
          if (Number.isFinite(value)) values.push(value)
        }
        return values
      }
      let limit = 0
      let spentFields = ["individualUsed", "pooledUsed", "totalSpend"]
      let fallbackFields = []
      let remainingField = null
      if (individualLimit > 0) {
        const pooledUsed = readFiniteNumber(su.pooledUsed)
        limit = individualLimit
        spentFields = ["individualUsed"]
        // totalSpend includes team spend, so it only stands in for a solo account.
        if (!isTeamAccount && !(pooledUsed > 0)) fallbackFields = ["totalSpend"]
        remainingField = "individualRemaining"
      } else if (pooledLimit > 0) {
        limit = pooledLimit
        spentFields = ["pooledUsed"]
        remainingField = "pooledRemaining"
      }
      if (limit > 0) {
        const remaining = remainingField ? readFiniteNumber(su[remainingField]) : NaN
        const used = onDemandSpendCents(reported(spentFields), limit,
          Number.isFinite(remaining) ? remaining : null, reported(fallbackFields))
        // Spend-limit fields are cents; the local fmt.dollars only rounds.
        lines.push(ctx.line.progress({
          label: "On-demand",
          used: ctx.fmt.dollars(used / 100),
          limit: ctx.fmt.dollars(limit / 100),
          format: { kind: "dollars" },
        }))
      }
    }

    return { plan: plan, lines: lines }
  }

  // Reported spend wins over limit minus remaining, which drifts when the
  // limit changes mid-cycle.
  function onDemandSpendCents(reported, limit, remaining, fallbackReported) {
    for (var i = 0; i < reported.length; i++) {
      if (reported[i] > 0) return reported[i]
    }
    if (remaining !== null) return Math.max(0, limit - remaining)
    for (var j = 0; j < fallbackReported.length; j++) {
      if (fallbackReported[j] > 0) return fallbackReported[j]
    }
    return reported.length > 0 ? reported[0] : 0
  }

  // Merged (unified billing) accounts report remaining credits in dollars-as-cents.
  function appendUnifiedCredits(ctx, balance, lines) {
    if (!balance || typeof balance !== "object") return
    var remaining = readFiniteNumber(balance.usdRemainingCents)
    if (!Number.isFinite(remaining)) return
    lines.push(ctx.line.text({
      label: "Credits",
      value: "$" + (Math.max(0, remaining) / 100).toFixed(2) + " left",
    }))
  }

  function appendUnifiedOnDemand(ctx, status, lines) {
    if (!status || typeof status !== "object") return
    if (typeof status.availability === "string" && status.availability !== "available") return
    var monthly = status.monthlyUsage
    if (!monthly || typeof monthly !== "object" || monthly.additionalUsageOff === true) return
    var limitCents = readFiniteNumber(monthly.limitCents)
    if (limitCents === 0) return
    var usedCents = readFiniteNumber(monthly.usedCents)
    var used = Number.isFinite(usedCents) ? Math.max(0, usedCents) / 100 : 0
    if (!Number.isFinite(limitCents) || limitCents < 0) {
      lines.push(ctx.line.text({ label: "On-demand", value: "$" + used.toFixed(2) }))
      return
    }
    var resetsAt = ctx.util.toIso(monthly.resetsAt)
    var startsAt = ctx.util.toIso(monthly.periodStart)
    var opts = {
      label: "On-demand",
      used: ctx.fmt.dollars(used),
      limit: ctx.fmt.dollars(limitCents / 100),
      format: { kind: "dollars" },
    }
    if (resetsAt) opts.resetsAt = resetsAt
    if (resetsAt && startsAt && Date.parse(resetsAt) > Date.parse(startsAt)) {
      opts.periodDurationMs = Date.parse(resetsAt) - Date.parse(startsAt)
    }
    lines.push(ctx.line.progress(opts))
  }

  function fetchUnifiedBilling(ctx, accessToken) {
    var balance = null
    try {
      var resp = connectPost(ctx, COMPLAT_CREDIT_BALANCE_URL, accessToken)
      if (resp.status >= 200 && resp.status < 300) balance = ctx.util.tryParseJson(resp.bodyText)
      else ctx.host.log.warn("complat credit balance returned status=" + resp.status)
    } catch (e) {
      ctx.host.log.warn("complat credit balance fetch failed: " + String(e))
    }
    var status = null
    var session = buildSessionToken(ctx, accessToken)
    if (session) {
      try {
        var statusResp = ctx.util.request({
          method: "GET",
          url: USAGE_STATUS_URL,
          headers: {
            Authorization: "Bearer " + accessToken,
            Cookie: "WorkosCursorSessionToken=" + session.sessionToken,
            Accept: "application/json",
            Origin: "https://cursor.com",
            Referer: "https://cursor.com/dashboard",
            "User-Agent": CURSOR_WEB_USER_AGENT,
          },
          timeoutMs: 10000,
        })
        if (statusResp.status >= 200 && statusResp.status < 300) status = ctx.util.tryParseJson(statusResp.bodyText)
        else ctx.host.log.warn("usage-status returned status=" + statusResp.status)
      } catch (e) {
        ctx.host.log.warn("usage-status fetch failed: " + String(e))
      }
    }
    return { creditBalance: balance, usageStatus: status }
  }

  function finalizePlanResult(ctx, planName, lines) {
    var plan = null
    if (planName) {
      var planLabel = ctx.fmt.planLabel(planName)
      if (planLabel) plan = planLabel
    }
    return { plan: plan, lines: lines }
  }

  /** True when REST /api/usage JSON looks like GetCurrentPeriodUsage (not gpt-4-only enterprise payload). */
  function isConnectUsageRestShape(u) {
    if (!u || typeof u !== "object") return false
    return (
      u.planUsage != null ||
      typeof u.enabled === "boolean" ||
      u.billingCycleStart != null ||
      u.billingCycleEnd != null ||
      u.spendLimitUsage != null ||
      typeof u.displayMessage === "string" ||
      typeof u.displayThreshold === "number"
    )
  }

  function buildRequestBasedResult(ctx, accessToken, planName, unavailableMessage) {
    var requestUsage = fetchRequestBasedUsage(ctx, accessToken)
    var lines = []

    if (requestUsage) {
      var gpt4 = requestUsage["gpt-4"]
      if (gpt4 && typeof gpt4.maxRequestUsage === "number" && gpt4.maxRequestUsage > 0) {
        var used = gpt4.numRequests || 0
        var limit = gpt4.maxRequestUsage

        var billingPeriodMs = 30 * 24 * 60 * 60 * 1000
        var cycleStart = requestUsage.startOfMonth
          ? ctx.util.parseDateMs(requestUsage.startOfMonth)
          : null
        var cycleEndMs = cycleStart ? cycleStart + billingPeriodMs : null

        lines.push(ctx.line.progress({
          label: "Requests",
          used: used,
          limit: limit,
          format: { kind: "count", suffix: "requests" },
          resetsAt: ctx.util.toIso(cycleEndMs),
          periodDurationMs: billingPeriodMs,
        }))
      }
    }

    if (lines.length > 0) {
      return finalizePlanResult(ctx, planName, lines)
    }

    if (requestUsage && isConnectUsageRestShape(requestUsage)) {
      var stripeBalanceCents = fetchStripeBalance(ctx, accessToken) || 0
      var creditGrants = null
      try {
        const creditsResp = connectPost(ctx, CREDITS_URL, accessToken)
        if (creditsResp.status >= 200 && creditsResp.status < 300) {
          creditGrants = ctx.util.tryParseJson(creditsResp.bodyText)
        }
      } catch (e) {
        ctx.host.log.warn("request-based: credit grants fetch failed: " + String(e))
      }
      try {
        var connectStyle = buildPlanAndLinesFromConnectStyleUsage(ctx, requestUsage, planName, {
          creditGrants: creditGrants,
          stripeBalanceCents: stripeBalanceCents,
        })
        if (connectStyle) {
          return connectStyle
        }
      } catch (e) {
        if (typeof e === "string") {
          if (e === "No active Cursor subscription." || e === "Total usage limit missing from API response.") {
            throw e
          }
          ctx.host.log.warn("request-based: connect-style parse failed: " + e)
        } else {
          ctx.host.log.warn("request-based: connect-style parse failed: " + String(e))
        }
      }
    }

    ctx.host.log.warn("request-based: no usage data available")
    throw unavailableMessage
  }

  function buildEnterpriseResult(ctx, accessToken, planName) {
    return buildRequestBasedResult(
      ctx,
      accessToken,
      planName,
      "Enterprise usage data unavailable. Try again later."
    )
  }

  function buildTeamRequestBasedResult(ctx, accessToken, planName) {
    return buildRequestBasedResult(
      ctx,
      accessToken,
      planName,
      "Team request-based usage data unavailable. Try again later."
    )
  }

  function buildUnknownRequestBasedResult(ctx, accessToken, planName) {
    return buildRequestBasedResult(
      ctx,
      accessToken,
      planName,
      "Cursor request-based usage data unavailable. Try again later."
    )
  }

  function cursorYyyymmdd(d) {
    var y = d.getFullYear()
    var m = String(d.getMonth() + 1).padStart(2, "0")
    var day = String(d.getDate()).padStart(2, "0")
    return String(y) + m + day
  }

  function cursorSince31DaysAgo() {
    var d = new Date()
    d.setDate(d.getDate() - 31)
    return cursorYyyymmdd(d)
  }

  function cursorUntilToday() {
    return cursorYyyymmdd(new Date())
  }

  function cursorAccountDisplayName(ctx) {
    var base = cursorBaseProviderId(ctx)
    var name = base === "cursor-nightly" ? "Cursor Nightly" : "Cursor"
    var label = ctx.account && ctx.account.label ? String(ctx.account.label).trim() : ""
    if (label) return name + " (" + label + ")"
    return name
  }

  function dayKeyFromCursorDate(rawDate) {
    if (!rawDate) return null
    var s = String(rawDate).trim()
    if (s.length >= 10 && s.charAt(4) === "-") return s.slice(0, 10)
    var digits = s.replace(/\D/g, "")
    if (digits.length >= 8) {
      return digits.slice(0, 4) + "-" + digits.slice(4, 6) + "-" + digits.slice(6, 8)
    }
    return null
  }

  function cursorActivityDayLabel(rawDate) {
    var key = dayKeyFromCursorDate(rawDate)
    if (!key) return String(rawDate || "").slice(0, 10) || "Activity"
    return Number(key.slice(5, 7)) + "/" + Number(key.slice(8, 10))
  }

  function fmtCursorTokens(n) {
    var v = Number(n)
    if (!Number.isFinite(v) || v < 0) return "0"
    if (v >= 1_000_000) return (v / 1_000_000).toFixed(1).replace(/\.0$/, "") + "M"
    if (v >= 1_000) return (v / 1_000).toFixed(1).replace(/\.0$/, "") + "k"
    return String(Math.round(v))
  }

  function queryCursorTranscriptDaily(ctx) {
    if (!sharedCredentialsAllowed(ctx)) return null
    if (!ctx.host.cursorLogs || typeof ctx.host.cursorLogs.queryDaily !== "function") return null
    try {
      var resp = ctx.host.cursorLogs.queryDaily({ since: cursorSince31DaysAgo() })
      if (!resp || resp.status !== "ok" || !resp.data || !Array.isArray(resp.data.daily)) return null
      return resp.data.daily
    } catch (e) {
      ctx.host.log.warn("cursor transcript daily query failed: " + String(e))
      return null
    }
  }

  function collectCursorActivityChartPoints(daily) {
    var points = []
    for (var i = 0; i < daily.length; i++) {
      var day = daily[i]
      var tokens = Number(day && (day.totalTokens != null ? day.totalTokens : day.total_tokens))
      if (!Number.isFinite(tokens) || tokens <= 0) continue
      var key = dayKeyFromCursorDate(day.date)
      if (!key) continue
      points.push({
        key: key,
        label: cursorActivityDayLabel(day.date),
        value: tokens,
        valueLabel: fmtCursorTokens(tokens) + " tok (est.)",
      })
    }
    return points
      .sort(function (a, b) { return a.key.localeCompare(b.key) })
      .slice(-31)
      .map(function (point) {
        return {
          label: point.label,
          value: point.value,
          valueLabel: point.valueLabel,
        }
      })
  }

  function pushCursorActivityChartLine(lines, ctx, daily) {
    var points = collectCursorActivityChartPoints(daily)
    if (points.length === 0) return
    lines.push(ctx.line.barChart({
      label: "Activity trend",
      points: points,
      note: "Estimated from local Cursor agent transcripts (not billing usage).",
      color: "#6B7280",
    }))
  }

  function persistCursorUsageDaily(ctx, daily, displayName) {
    if (!ctx.host.usageDaily || typeof ctx.host.usageDaily.ingest !== "function") return
    if (!daily || !daily.length) return
    try {
      ctx.host.usageDaily.ingest({
        displayName: displayName,
        source: "cursor_transcripts",
        daily: daily,
      })
    } catch (e) { /* ignore */ }
  }

  function formatCompactTokens(n) {
    var num = Number(n) || 0
    if (num >= 1000000) return (num / 1000000).toFixed(1) + "M tokens"
    if (num >= 1000) return (num / 1000).toFixed(1) + "K tokens"
    return String(num) + " tokens"
  }

  function attachCursorMtdUsage(ctx, result) {
    if (!result || !Array.isArray(result.lines)) return result
    if (!ctx.host.cursorUsageExport || typeof ctx.host.cursorUsageExport.queryMtd !== "function") return result
    try {
      var resp = ctx.host.cursorUsageExport.queryMtd({})
      if (!resp || resp.status !== "ok" || !resp.data) return result
      var d = resp.data
      var inputTok = Number(d.inputTokens) || 0
      var outputTok = Number(d.outputTokens) || 0
      var total = d.totalTokens != null ? d.totalTokens : inputTok + outputTok
      var value = formatCompactTokens(total)
      if (inputTok > 0 || outputTok > 0) {
        value = formatCompactTokens(inputTok) + " in · " + formatCompactTokens(outputTok) + " out"
        if (d.costUsd != null && Number(d.costUsd) > 0) value += " · $" + Number(d.costUsd).toFixed(2)
      } else if (d.costUsd != null && Number(d.costUsd) > 0) {
        value += " · $" + Number(d.costUsd).toFixed(2)
      }
      result.lines.push(ctx.line.text({
        label: "MTD usage",
        value: value,
        subtitle: "From Cursor dashboard export (billing data)",
      }))
    } catch (e) { /* ignore */ }
    return result
  }

  // Tokscale's cache is machine-wide and carries no account identity. Like the
  // shared CLI auth file, it may only stand in for the default stable account,
  // never for an explicitly configured provider credential.
  // A configured provider credential, even a blank one, is an explicit account.
  function cursorLocalCacheAllowed(ctx, authSource) {
    if (!["sqlite", "keychain", "cli-file"].includes(authSource)) return false
    try {
      if (ctx.host.credentials && typeof ctx.host.credentials.get === "function" && ctx.host.credentials.get()) return false
    } catch (_) {
      return false
    }
    return sharedCredentialsAllowed(ctx) && (!ctx.provider?.instanceId || ctx.provider.instanceId === "cursor")
  }

  function persistCursorBillingDaily(ctx, displayName, authSource) {
    if (!ctx.host.cursorUsageExport || typeof ctx.host.cursorUsageExport.queryDaily !== "function") return
    if (!ctx.host.usageDaily || typeof ctx.host.usageDaily.ingest !== "function") return
    try {
      var resp = ctx.host.cursorUsageExport.queryDaily({
        since: cursorSince31DaysAgo(),
        until: cursorUntilToday(),
        localCache: cursorLocalCacheAllowed(ctx, authSource),
      })
      if (!resp || resp.status !== "ok" || !resp.data || !Array.isArray(resp.data.daily)) return
      if (!resp.data.daily.length) return
      var tokscale = resp.data.source === "tokscale"
      var daily = resp.data.daily.map(function (row) {
        return {
          date: row.date,
          totalTokens: row.totalTokens,
          inputTokens: row.inputTokens,
          outputTokens: row.outputTokens,
          costUsd: row.costKnown === false ? null : row.costUsd,
          costKnown: row.costKnown !== false,
        }
      })
      ctx.host.usageDaily.ingest(tokscale ? {
        displayName: displayName,
        source: "cursor_tokscale_cache",
        costSource: "tokscale-local-cache",
        daily: daily,
      } : {
        displayName: displayName,
        source: "cursor_billing",
        daily: daily,
      })
    } catch (e) {
      ctx.host.log.warn("cursor billing daily ingest failed: " + String(e))
    }
  }

  function attachCursorTranscriptActivity(ctx, result) {
    if (!result || !Array.isArray(result.lines)) return result
    var daily = queryCursorTranscriptDaily(ctx)
    if (!daily || !daily.length) return result
    var displayName = cursorAccountDisplayName(ctx)
    persistCursorUsageDaily(ctx, daily, displayName)
    pushCursorActivityChartLine(result.lines, ctx, daily)
    return result
  }

  function attachCursorBillingDaily(ctx, result, authSource) {
    if (!result) return result
    persistCursorBillingDaily(ctx, cursorAccountDisplayName(ctx), authSource)
    return result
  }

  function attachGrokBotUsage(ctx, result, accessToken) {
    if (!result || !Array.isArray(result.lines) || !accessToken) return result
    try {
      const resp = connectPost(ctx, GROK_BOT_USAGE_URL, accessToken, 3000)
      if (resp.status < 200 || resp.status >= 300) return result
      const usage = ctx.util.tryParseJson(resp.bodyText)
      if (!usage || usage.usesPooledEnterpriseAllowance === true ||
          usage.hasNonZeroIncludedLimit === false || usage.includedLimitZero === true) return result
      const percent = readFiniteNumber(usage.usagePercent)
      if (!Number.isFinite(percent) || percent < 0) return result
      const resetMs = ctx.util.parseDateMs(usage.nextResetTimestampUtc)
      const startMs = ctx.util.parseDateMs(usage.currentPeriodStart)
      const paid = usage.hasNonZeroIncludedLimit === true || usage.includedLimitZero === false
      const requestsPrimary = result.lines.some(item => item.type === 'progress' && item.label === 'Requests')
      if (usage.isUnified === true && paid && Number.isFinite(resetMs) && resetMs > Date.parse(ctx.nowIso) && !requestsPrimary) {
        result.lines = result.lines.filter(item => !['Total usage','Cursor Models','Other Models','Grok Bot usage'].includes(item.label))
        result.lines.unshift(ctx.line.progress({label:'Weekly',used:Math.min(100,percent),limit:100,format:{kind:'percent'},
          resetsAt:ctx.util.toIso(resetMs),periodDurationMs:7*24*60*60*1000}))
        return result
      }
      const line = ctx.line.progress({
        label: "Grok Bot usage",
        used: Math.min(100, percent),
        limit: 100,
        format: { kind: "percent" },
        resetsAt: Number.isFinite(resetMs) ? ctx.util.toIso(resetMs) : undefined,
        periodDurationMs: paid ? 7*24*60*60*1000 : Number.isFinite(startMs) && Number.isFinite(resetMs) && resetMs > startMs
          ? resetMs - startMs : 7 * 24 * 60 * 60 * 1000,
      })
      let insertAt = result.lines.length
      for (const label of ["Other Models", "Cursor Models", "Total usage"]) {
        const index = result.lines.findIndex((item) => item.label === label)
        if (index >= 0) { insertAt = index + 1; break }
      }
      result.lines.splice(insertAt, 0, line)
    } catch (_) {
      ctx.host.log.warn("Cursor Grok Bot quota unavailable")
    }
    return result
  }

  function probeImpl(ctx, state) {
    const authState = loadAuthState(ctx)
    let accessToken = authState.accessToken
    const refreshTokenValue = authState.refreshToken
    const authSource = authState.source
    state.authSource = authSource

    if (
      authSource === "provider-account" &&
      isCrossusageDevMockCredential(accessToken, refreshTokenValue)
    ) {
      return buildCrossusageDevMockProbeOutput(ctx)
    }

    if (!accessToken && !refreshTokenValue) {
      ctx.host.log.error("probe failed: no access or refresh token in sqlite/keychain")
      throw "Not logged in. Cursor encrypted sign-ins require `agent login` for the stable CLI, or explicit provider credentials. " + LOGIN_HINT
    }

    ctx.host.log.info("tokens loaded from " + authSource + ": accessToken=" + (accessToken ? "yes" : "no") + " refreshToken=" + (refreshTokenValue ? "yes" : "no"))

    const nowMs = Date.now()

    // Proactively refresh if token is expired or about to expire
    if (needsRefresh(ctx, accessToken, nowMs)) {
      ctx.host.log.info("token needs refresh (expired or expiring soon)")
      let refreshed = null
      try {
        refreshed = refreshToken(ctx, refreshTokenValue, authSource)
      } catch (e) {
        // If refresh fails but we have an access token, try it anyway
        ctx.host.log.warn("refresh failed but have access token, will try: " + String(e))
        if (!accessToken) throw e
      }
      if (refreshed) {
        accessToken = refreshed
      } else if (!accessToken) {
        ctx.host.log.error("refresh failed and no access token available")
        throw "Not logged in. Cursor encrypted sign-ins require `agent login` for the stable CLI, or explicit provider credentials. " + LOGIN_HINT
      }
    }

    let usageResp
    let didRefresh = false
    try {
      usageResp = ctx.util.retryOnceOnAuth({
        request: (token) => {
          try {
            return connectPost(ctx, USAGE_URL, token || accessToken)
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
          const refreshed = refreshToken(ctx, refreshTokenValue, authSource)
          if (refreshed) accessToken = refreshed
          return refreshed
        },
      })
    } catch (e) {
      if (typeof e === "string") throw e
      ctx.host.log.error("usage request failed: " + String(e))
      throw "Usage request failed. Check your connection."
    }

    state.accessToken = accessToken
    if (ctx.util.isAuthStatus(usageResp.status)) {
      ctx.host.log.error("usage returned auth error after all retries: status=" + usageResp.status)
      throw "Token expired. " + LOGIN_HINT
    }

    if (usageResp.status < 200 || usageResp.status >= 300) {
      const bodySnippet =
        typeof usageResp.bodyText === "string" ? usageResp.bodyText.slice(0, 240) : ""
      ctx.host.log.error(
        "usage returned error: status=" + usageResp.status + " body=" + bodySnippet
      )

      var connectDetail = null
      // Connect/gRPC-Web sometimes returns 400/403 while other endpoints or cursor.com still work.
      if (usageResp.status === 400 || usageResp.status === 403) {
        connectDetail = extractConnectUsageErrorDetail(ctx, usageResp.bodyText)
        ctx.host.log.warn(
          "GetCurrentPeriodUsage returned " +
            String(usageResp.status) +
            "; detail=" +
            String(connectDetail) +
            "; trying GetUsageLimitStatusAndActiveGrants, then REST, then Stripe summary"
        )

        try {
          var lgResp = connectPost(ctx, USAGE_LIMIT_GRANTS_URL, accessToken)
          if (lgResp.status >= 200 && lgResp.status < 300) {
            var lgRaw = ctx.util.tryParseJson(lgResp.bodyText)
            var usageShape = normalizeLimitGrantsToUsageShape(lgRaw)
            if (usageShape) {
              var planNameLg = ""
              try {
                var planRespLg = connectPost(ctx, PLAN_URL, accessToken)
                if (planRespLg.status >= 200 && planRespLg.status < 300) {
                  var planLg = ctx.util.tryParseJson(planRespLg.bodyText)
                  if (planLg && planLg.planInfo && planLg.planInfo.planName) {
                    planNameLg = planLg.planInfo.planName
                  }
                }
              } catch (ePlan) {
                ctx.host.log.warn("plan info during limit-grants fallback failed: " + String(ePlan))
              }
              var creditGrantsLg = null
              try {
                var creditsRespLg = connectPost(ctx, CREDITS_URL, accessToken)
                if (creditsRespLg.status >= 200 && creditsRespLg.status < 300) {
                  creditGrantsLg = ctx.util.tryParseJson(creditsRespLg.bodyText)
                }
              } catch (eCr) {
                ctx.host.log.warn("credit grants during limit-grants fallback failed: " + String(eCr))
              }
              var stripeBalanceLg = fetchStripeBalance(ctx, accessToken) || 0
              try {
                var builtLg = buildPlanAndLinesFromConnectStyleUsage(ctx, usageShape, planNameLg, {
                  creditGrants: creditGrantsLg,
                  stripeBalanceCents: stripeBalanceLg,
                })
                if (builtLg) return builtLg
              } catch (eBuild) {
                ctx.host.log.warn("limit-grants connect-style build failed: " + String(eBuild))
              }
            }
          } else {
            ctx.host.log.warn(
              "GetUsageLimitStatusAndActiveGrants returned status=" + lgResp.status
            )
          }
        } catch (eLg) {
          ctx.host.log.warn("GetUsageLimitStatusAndActiveGrants request failed: " + String(eLg))
        }

        try {
          return buildUnknownRequestBasedResult(ctx, accessToken, "")
        } catch (e) {
          ctx.host.log.warn("REST usage fallback after Connect error failed: " + String(e))
        }

        try {
          var partialStripe = buildPartialStripeSubscriptionResult(ctx, accessToken, connectDetail)
          if (partialStripe) return partialStripe
        } catch (eP) {
          ctx.host.log.warn("partial stripe fallback failed: " + String(eP))
        }

        throw buildConnectFallbackFailedMessage(connectDetail)
      }

      throw "Usage request failed (HTTP " + String(usageResp.status) + "). Try again later."
    }

    ctx.host.log.info("usage fetch succeeded")

    const usage = ctx.util.tryParseJson(usageResp.bodyText)
    if (usage === null) {
      throw "Usage response invalid. Try again later."
    }

    // Fetch plan info early (needed for request-based fallback detection)
    let planName = ""
    let planInfoUnavailable = false
    let isMerged = false
    try {
      const planResp = connectPost(ctx, PLAN_URL, accessToken)
      if (planResp.status >= 200 && planResp.status < 300) {
        const plan = ctx.util.tryParseJson(planResp.bodyText)
        isMerged = !!(plan && plan.isMerged === true)
        if (plan && plan.planInfo && plan.planInfo.planName) {
          planName = plan.planInfo.planName
        }
      } else {
        planInfoUnavailable = true
        ctx.host.log.warn("plan info returned error: status=" + planResp.status)
      }
    } catch (e) {
      planInfoUnavailable = true
      ctx.host.log.warn("plan info fetch failed: " + String(e))
    }

    const normalizedPlanName = typeof planName === "string"
      ? planName.toLowerCase()
      : ""

    const hasPlanUsage = !!usage.planUsage
    const hasPlanUsageLimit = hasPlanUsage &&
      typeof usage.planUsage.limit === "number" &&
      Number.isFinite(usage.planUsage.limit)
    const planUsageLimitMissing = hasPlanUsage && !hasPlanUsageLimit && !getConnectUsageMetricFlags(usage).hasModelPools
    const hasTotalUsagePercent = hasPlanUsage &&
      typeof usage.planUsage.totalPercentUsed === "number" &&
      Number.isFinite(usage.planUsage.totalPercentUsed)

    // Enterprise and some Team request-based accounts can return no planUsage
    // or a planUsage object without limit from the Connect API.
    const needsRequestBasedFallback = usage.enabled !== false && (!hasPlanUsage || planUsageLimitMissing) && (
      normalizedPlanName === "enterprise" ||
      normalizedPlanName === "team"
    )
    if (needsRequestBasedFallback) {
      if (normalizedPlanName === "enterprise") {
        ctx.host.log.info("detected enterprise account, using REST usage API")
        return buildEnterpriseResult(ctx, accessToken, planName)
      }
      ctx.host.log.info("detected team request-based account, using REST usage API")
      return buildTeamRequestBasedResult(ctx, accessToken, planName)
    }

    const needsFallbackWithoutPlanInfo = usage.enabled !== false &&
      (!hasPlanUsage || planUsageLimitMissing) &&
      !hasTotalUsagePercent &&
      !normalizedPlanName &&
      planInfoUnavailable
    if (needsFallbackWithoutPlanInfo) {
      ctx.host.log.info("plan info unavailable with missing planUsage, attempting REST usage API fallback")
      return buildUnknownRequestBasedResult(ctx, accessToken, planName)
    }

    if (usage.enabled !== false && planUsageLimitMissing && !hasTotalUsagePercent) {
      ctx.host.log.warn("planUsage.limit missing, attempting REST usage API fallback")
      try {
        return buildUnknownRequestBasedResult(ctx, accessToken, planName)
      } catch (e) {
        ctx.host.log.warn("REST usage fallback unavailable: " + String(e))
      }
    }

    // Team plans may omit `enabled` even with valid plan usage data.
    if (usage.enabled === false || !usage.planUsage) {
      throw "No active Cursor subscription."
    }

    // Merged (unified billing) accounts keep credits and on-demand spend in
    // separate services; the legacy grant and spend-limit fields do not apply.
    if (isMerged) {
      const unifiedResult = buildPlanAndLinesFromConnectStyleUsage(ctx, usage, planName, {
        unified: fetchUnifiedBilling(ctx, accessToken),
      })
      if (unifiedResult) return unifiedResult
    }

    let creditGrants = null
    try {
      const creditsResp = connectPost(ctx, CREDITS_URL, accessToken)
      if (creditsResp.status >= 200 && creditsResp.status < 300) {
        creditGrants = ctx.util.tryParseJson(creditsResp.bodyText)
      }
    } catch (e) {
      ctx.host.log.warn("credit grants fetch failed: " + String(e))
    }

    const stripeBalanceCents = fetchStripeBalance(ctx, accessToken) || 0

    const connectResult = buildPlanAndLinesFromConnectStyleUsage(ctx, usage, planName, {
      creditGrants: creditGrants,
      stripeBalanceCents: stripeBalanceCents,
    })
    if (connectResult === null) {
      ctx.host.log.warn("team-inferred account missing planUsage.limit, attempting REST usage API fallback")
      return buildUnknownRequestBasedResult(ctx, accessToken, planName)
    }
    return connectResult
  }

  function probe(ctx) {
    var state = {}
    var result = probeImpl(ctx, state)
    result = attachGrokBotUsage(ctx, result, state.accessToken)
    result = attachCursorTranscriptActivity(ctx, result)
    result = attachCursorBillingDaily(ctx, result, state.authSource)
    return attachCursorMtdUsage(ctx, result)
  }

  var pluginId = globalThis.__OPENUSAGE_PLUGIN_REGISTRATION_ID__ || "cursor"
  globalThis.__openusage_plugin = { id: pluginId, probe }
})()
