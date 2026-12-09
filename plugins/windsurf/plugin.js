(function () {
  var CLOUD_SERVICE = "exa.seat_management_pb.SeatManagementService"
  var CLOUD_URL = "https://server.self-serve.windsurf.com"
  var CLOUD_COMPAT_VERSION = "1.108.2"
  var LOGIN_HINT = "Start Windsurf or sign in and try again."
  var QUOTA_HINT = "Windsurf quota data unavailable. Try again later."
  var DAY_MS = 24 * 60 * 60 * 1000
  var WEEK_MS = 7 * DAY_MS

  var VARIANTS = [
    { marker: "devin-windsurf", ideName: "windsurf", appDir: "Devin" },
    { marker: "devin-next-windsurf", ideName: "windsurf-next", appDir: "Devin - Next" },
    { marker: "windsurf", ideName: "windsurf", appDir: "Windsurf" },
    { marker: "windsurf-next", ideName: "windsurf-next", appDir: "Windsurf - Next" },
  ]

  function resolveVariants(ctx) {
    var settings = (ctx.provider && ctx.provider.settings) || {}
    var selected = settings.ideVariant
    if (selected && !VARIANTS.some(function(v) { return v.marker === selected })) {
      throw {code: "failed", message: "Unknown settings.ideVariant. Use windsurf, windsurf-next, devin-windsurf or devin-next-windsurf."}
    }
    if (settings.userDataDir && !selected) {
      throw {code: "failed", message: "Set settings.ideVariant together with settings.userDataDir."}
    }
    return VARIANTS.filter(function(v) { return !selected || v.marker === selected }).map(function(v) {
      var root = settings.userDataDir || ctx.host.fs.appSupportPath(v.appDir)
      if (!root) throw {code: "failed", message: "IDE data directory unavailable. Set settings.ideVariant and settings.userDataDir."}
      return {marker: v.marker, ideName: v.ideName, stateDb: root.replace(/[\\/]+$/, "") + "/User/globalStorage/state.vscdb"}
    })
  }

  function readFiniteNumber(value) {
    if (typeof value === "number") return Number.isFinite(value) ? value : null
    if (typeof value !== "string") return null
    var trimmed = value.trim()
    if (!trimmed) return null
    var parsed = Number(trimmed)
    return Number.isFinite(parsed) ? parsed : null
  }

  function clampPercent(value) {
    if (!Number.isFinite(value)) return 0
    if (value < 0) return 0
    if (value > 100) return 100
    return value
  }

  function loadApiKey(ctx, variant) {
    try {
      var rows = ctx.host.sqlite.query(
        variant.stateDb,
        "SELECT value FROM ItemTable WHERE key = 'windsurfAuthStatus' LIMIT 1"
      )
      var parsed = ctx.util.tryParseJson(rows)
      if (!parsed || !parsed.length || !parsed[0].value) return null
      var auth = ctx.util.tryParseJson(parsed[0].value)
      if (!auth || !auth.apiKey) return null
      return auth.apiKey
    } catch (e) {
      ctx.host.log.warn("failed to read API key from " + variant.marker + ": " + String(e))
      return null
    }
  }

  function callCloud(ctx, apiKey, variant) {
    try {
      var resp = ctx.host.http.request({
        method: "POST",
        url: CLOUD_URL + "/" + CLOUD_SERVICE + "/GetUserStatus",
        headers: {
          "Content-Type": "application/json",
          "Connect-Protocol-Version": "1",
        },
        bodyText: JSON.stringify({
          metadata: {
            apiKey: apiKey,
            ideName: variant.ideName,
            ideVersion: CLOUD_COMPAT_VERSION,
            extensionName: variant.ideName,
            extensionVersion: CLOUD_COMPAT_VERSION,
            locale: "en",
          },
        }),
        timeoutMs: 15000,
      })
      if (resp.status < 200 || resp.status >= 300) {
        ctx.host.log.warn("cloud request returned status " + resp.status + " for " + variant.marker)
        if (ctx.util && typeof ctx.util.isAuthStatus === "function" && ctx.util.isAuthStatus(resp.status)) {
          return { __openusageAuthError: true }
        }
        return null
      }
      return ctx.util.tryParseJson(resp.bodyText)
    } catch (e) {
      ctx.host.log.warn("cloud request failed for " + variant.marker + ": " + String(e))
      return null
    }
  }

  function unixSecondsToIso(ctx, value) {
    var seconds = readFiniteNumber(value)
    if (seconds === null) return null
    return ctx.util.toIso(seconds * 1000)
  }

  function formatDollarsFromMicros(value) {
    var micros = readFiniteNumber(value)
    if (micros === null) return null
    if (!Number.isFinite(micros)) return null
    if (micros < 0) micros = 0
    return "$" + (micros / 1000000).toFixed(2)
  }

  // Protobuf omits a zero remaining percentage, so a window with a positive
  // reset but no remaining field is exhausted. Windows with neither field are absent.
  function buildQuotaLine(ctx, label, remainingPercent, resetAtUnix, periodDurationMs) {
    var remaining = readFiniteNumber(remainingPercent)
    var resetSeconds = readFiniteNumber(resetAtUnix)
    var resetsAt = resetSeconds !== null && resetSeconds > 0 ? unixSecondsToIso(ctx, resetSeconds) : null
    if (remaining === null && !resetsAt) return null
    var line = {
      label: label,
      used: clampPercent(100 - (remaining === null ? 0 : remaining)),
      limit: 100,
      format: { kind: "percent" },
      periodDurationMs: periodDurationMs,
    }
    if (resetsAt) line.resetsAt = resetsAt
    return ctx.line.progress(line)
  }

  function buildOutput(ctx, userStatus) {
    var planStatus = (userStatus && userStatus.planStatus) || {}

    var planInfo = planStatus.planInfo || {}
    var planName = typeof planInfo.planName === "string" && planInfo.planName.trim()
      ? planInfo.planName.trim()
      : "Unknown"

    var extraUsageBalance = formatDollarsFromMicros(planStatus.overageBalanceMicros)
    var dailyLine = buildQuotaLine(ctx, "Daily quota", planStatus.dailyQuotaRemainingPercent, planStatus.dailyQuotaResetAtUnix, DAY_MS)
    var weeklyLine = buildQuotaLine(ctx, "Weekly quota", planStatus.weeklyQuotaRemainingPercent, planStatus.weeklyQuotaResetAtUnix, WEEK_MS)

    if (!dailyLine && !weeklyLine) throw QUOTA_HINT

    var lines = [dailyLine, weeklyLine].filter(Boolean)
    if (extraUsageBalance) {
      lines.push(ctx.line.text({ label: "Extra usage balance", value: extraUsageBalance }))
    }

    return {
      plan: planName,
      lines: lines,
    }
  }

  function probe(ctx) {
    var sawApiKey = false
    var sawAuthFailure = false

    var candidates = resolveVariants(ctx).map(function(variant) {
      return {variant: variant, apiKey: loadApiKey(ctx, variant)}
    }).filter(function(candidate) { return !!candidate.apiKey })
    if (candidates.length > 1) {
      throw {code: "failed", message: "Multiple Windsurf/Devin installations are signed in. Select settings.ideVariant to choose one account."}
    }
    for (var i = 0; i < candidates.length; i++) {
      var variant = candidates[i].variant
      var apiKey = candidates[i].apiKey
      sawApiKey = true

      var data = callCloud(ctx, apiKey, variant)
      if (data && data.__openusageAuthError) {
        sawAuthFailure = true
        continue
      }
      if (!data || !data.userStatus) continue

      try {
        return buildOutput(ctx, data.userStatus)
      } catch (e) {
        if (e === QUOTA_HINT) {
          ctx.host.log.warn("quota contract unavailable for " + variant.marker)
          continue
        }
        throw e
      }
    }

    if (sawAuthFailure) throw LOGIN_HINT
    if (sawApiKey) throw QUOTA_HINT
    throw LOGIN_HINT
  }

  globalThis.__openusage_plugin = { id: "windsurf", probe: probe }
})()
