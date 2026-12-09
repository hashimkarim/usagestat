(function () {
  // Antigravity limits come only from the official CLI: `agy usage --json`.
  // Google's Antigravity terms forbid third-party use of its credentials and
  // internal language-server interfaces, so this provider never reads tokens,
  // calls Cloud Code, or talks to the IDE. The host runs agy at most once every
  // five minutes per provider instance (a manual refresh bypasses that) and
  // returns the last reading in between.
  var SESSION_MS = 5 * 60 * 60 * 1000
  var WEEK_MS = 7 * 24 * 60 * 60 * 1000
  // Gemini models and third-party (Claude/GPT) models are metered apart.
  var BUCKETS = [
    { id: "gemini-5h", window: "5h", label: "Gemini 5h", period: SESSION_MS },
    { id: "gemini-weekly", window: "weekly", label: "Gemini Weekly", period: WEEK_MS },
    { id: "gemini-argon-wtu-weekly", window: "weekly", label: "Argon Weekly", period: WEEK_MS },
    { id: "3p-5h", window: "5h", label: "Other 5h", period: SESSION_MS },
    { id: "3p-weekly", window: "weekly", label: "Other Weekly", period: WEEK_MS },
  ]
  var INSTALL_MESSAGE = "Install the Antigravity CLI (agy) 1.5.22 or newer to see limits."
  var UPDATE_MESSAGE = "Update Antigravity to 1.5.22 or newer to see limits."
  var SIGN_IN_MESSAGE = "Sign in to Antigravity (run `agy`) to see limits."
  var FAILED_MESSAGE = "Antigravity CLI couldn't report usage. Try again later."

  function signIn() {
    return { code: "missing-auth", message: SIGN_IN_MESSAGE }
  }

  // agy reports an unused window's reset as missing, zero or the Unix epoch.
  function resetIso(value) {
    var ms = typeof value === "string" && value.trim() ? Date.parse(value) : NaN
    if (typeof value === "number") ms = value < 1e10 ? value * 1000 : value
    return Number.isFinite(ms) && ms > 0 ? new Date(ms).toISOString() : null
  }

  function line(ctx, spec, bucket) {
    var opts = {
      label: spec.label,
      used: Math.round((1 - bucket.remaining_fraction) * 1000) / 10,
      limit: 100,
      format: { kind: "percent" },
      periodDurationMs: spec.period,
    }
    var reset = resetIso(bucket.reset_time)
    if (reset) opts.resetsAt = reset
    return ctx.line.progress(opts)
  }

  // Lines in BUCKETS order. Unknown, disabled or malformed buckets, and a
  // window that does not match the bucket id, are skipped.
  function parseUsage(ctx, data) {
    if (!data || data.status !== "SUCCESS" || !data.command || data.command.name !== "usage") return null
    var groups = data.command.data && Array.isArray(data.command.data.groups) ? data.command.data.groups : []
    var found = {}
    for (var i = 0; i < groups.length; i += 1) {
      var buckets = groups[i] && Array.isArray(groups[i].buckets) ? groups[i].buckets : []
      for (var j = 0; j < buckets.length; j += 1) {
        var bucket = buckets[j]
        if (!bucket || bucket.disabled === true || found[bucket.id]) continue
        var spec = BUCKETS.find(function (item) { return item.id === bucket.id })
        var fraction = bucket.remaining_fraction
        if (!spec || bucket.window !== spec.window) continue
        if (typeof fraction !== "number" || !(fraction >= 0 && fraction <= 1)) continue
        found[bucket.id] = bucket
      }
    }
    return BUCKETS.filter(function (spec) { return found[spec.id] }).map(function (spec) {
      return line(ctx, spec, found[spec.id])
    })
  }

  function failure(reading, data) {
    var text = [reading.stdout, reading.stderr, data && typeof data.response === "string" ? data.response : ""].join("\n")
    if (/unexpected argument ["']?usage|unrecognized subcommand ["']?usage/i.test(text)) return UPDATE_MESSAGE
    if (/sign in to view account usage|not signed in|not logged in|please sign in/i.test(text)) return signIn()
    // A build without the usage command may answer with another command's JSON.
    if (data && typeof data === "object" && !(data.command && data.command.name === "usage")) return UPDATE_MESSAGE
    return FAILED_MESSAGE
  }

  function probe(ctx) {
    var reading = JSON.parse(ctx.host.agy.usageJson())
    if (reading.outcome === "not-installed") throw INSTALL_MESSAGE
    if (reading.outcome === "timed-out") throw "timed-out: Antigravity CLI timed out. Try again later."
    if (reading.outcome !== "exited") throw FAILED_MESSAGE
    var data = reading.exitCode === 0 ? ctx.util.tryParseJson(reading.stdout) : null
    var lines = data ? parseUsage(ctx, data) : null
    if (lines === null) {
      var detail = String(reading.stderr || "").trim().split("\n")[0].slice(0, 200)
      ctx.host.log.warn("agy usage exited " + reading.exitCode + (detail ? ": " + detail : ""))
      throw failure(reading, data)
    }
    if (!lines.length) throw { code: "no-data", message: "Antigravity CLI reported no usage limits." }
    return { source: "cli", fetchedAt: reading.fetchedAt, lines: lines }
  }

  globalThis.__usagestat_plugin = { id: "antigravity", probe: probe }
})()
