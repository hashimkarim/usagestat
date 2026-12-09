(function () {
  var BASE_URL = "https://admin.mistral.ai"
  var USER_AGENT = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/124.0.0.0 Safari/537.36"

  function getCookieHeader(ctx) {
    var provider = ctx.provider || {}
    var raw = Object.prototype.hasOwnProperty.call(provider, 'cookieHeader') ? provider.cookieHeader :
      provider.instanceId && provider.instanceId !== 'mistral' ? null : ctx.host.env.get("MISTRAL_COOKIE")
    if (!raw || !raw.trim()) {
      throw "Set MISTRAL_COOKIE to your cookie header from admin.mistral.ai. Include csrftoken if present."
    }
    return raw.trim()
  }

  function extractCsrf(cookieHeader) {
    var parts = cookieHeader.split(";")
    for (var i = 0; i < parts.length; i++) {
      var pair = parts[i].trim()
      var eq = pair.indexOf("=")
      if (eq < 0) continue
      var name = pair.slice(0, eq).trim()
      if (name === "csrftoken") return pair.slice(eq + 1).trim()
    }
    return null
  }

  function currentMonthYear() {
    var now = new Date()
    return { month: now.getUTCMonth() + 1, year: now.getUTCFullYear() }
  }

  function aggregateModels(models, prices, countsTokens) {
    var total = 0
    var complete = true
    var inputTokens = 0
    var outputTokens = 0
    if (!models) return { cost: 0, complete: true, inputTokens: 0, outputTokens: 0 }
    var keys = Object.keys(models)
    for (var i = 0; i < keys.length; i++) {
      var data = models[keys[i]]
      for (var entries of [data.input, data.output, data.cached]) {
        var sum = sumEntries(entries, prices)
        total += sum.cost
        complete = complete && sum.complete
      }
      if (countsTokens !== false) {
        inputTokens += countEntries(data.input)
        outputTokens += countEntries(data.output)
      }
    }
    if (!Number.isFinite(total)) throw new Error('Invalid Mistral billing total.')
    return { cost: total, complete: complete, inputTokens: inputTokens, outputTokens: outputTokens }
  }

  function priceKey(entry, unqualified) {
    return JSON.stringify([entry.event_type ?? null, entry.billing_metric ?? null, entry.billing_group ?? null,
      unqualified ? null : entry.api_zone ?? null, unqualified ? null : entry.service_tier ?? null])
  }

  function sumEntries(entries, prices) {
    if (!entries) return { cost: 0, complete: true }
    var total = 0
    var complete = true
    for (var i = 0; i < entries.length; i++) {
      var e = entries[i]
      var paid = e.value_paid != null ? e.value_paid : (e.value || 0)
      if (typeof paid !== 'number' || !Number.isFinite(paid) || paid < 0)
        throw new Error('Invalid Mistral billed quantity.')
      if (paid === 0) continue
      // A different event type, region or tier must never supply the price.
      // Legacy unqualified rows are the only supported fallback.
      var price = prices.get(priceKey(e, false)) ?? prices.get(priceKey(e, true))
      if (price === undefined) complete = false
      else total += paid * price
    }
    return { cost: total, complete: complete }
  }

  function countEntries(entries) {
    if (!entries) return 0
    var total = 0
    for (var i = 0; i < entries.length; i++) {
      var e = entries[i]
      total += Number(e.value != null ? e.value : (e.value_paid || 0))
    }
    if (!Number.isSafeInteger(total) || total < 0) throw new Error('Invalid Mistral token total.')
    return total
  }

  function buildPriceIndex(prices) {
    var index = new Map()
    if (!prices) return index
    for (var i = 0; i < prices.length; i++) {
      var p = prices[i]
      var validPrice = typeof p.price === 'number' || (typeof p.price === 'string' && p.price.trim() !== '')
      var price = validPrice ? Number(p.price) : NaN
      if (p.billing_metric && p.billing_group && Number.isFinite(price) && price >= 0) {
        index.set(priceKey(p, false), price)
      }
    }
    return index
  }

  function subscriptionBudgets(html) {
    if (typeof html !== 'string' || html.length > 2 * 1024 * 1024) throw new Error('Invalid subscription page.')
    var chunks = [], marker = 'self.__next_f.push(', cursor = 0
    while ((cursor = html.indexOf(marker, cursor)) >= 0) {
      cursor += marker.length
      var start = cursor, stack = [], quoted = false, escaped = false
      while (/\s/.test(html[start] || '') && start < html.length) start++
      if (html[start] !== '[') continue
      for (var end = start; end < html.length; end++) {
        var ch = html[end]
        if (quoted) { if (escaped) escaped = false; else if (ch === '\\') escaped = true; else if (ch === '"') quoted = false }
        else if (ch === '"') quoted = true
        else if (ch === '[' || ch === '{') stack.push(ch === '[' ? ']' : '}')
        else if (ch === ']' || ch === '}') {
          if (stack.pop() !== ch) throw new Error('Invalid subscription record.')
          if (!stack.length) {
            var value = JSON.parse(html.slice(start,end+1))
            if (value[0] === 1 && typeof value[1] === 'string') chunks.push(value[1])
            cursor = end+1; break
          }
        }
      }
    }
    // Flight's text/binary records are byte-counted and may contain fake JSON rows.
    var stream = encodeURIComponent(chunks.join('')).replace(/%([0-9A-F]{2})/g, function(_,hex){return String.fromCharCode(parseInt(hex,16))})
    var found = new Map()
    function budget(raw) {
      if (!raw || typeof raw.usage_percentage !== 'number' || !Number.isFinite(raw.usage_percentage) || raw.usage_percentage < 0 ||
          typeof raw.initial_budget !== 'number' || !Number.isFinite(raw.initial_budget) || raw.initial_budget <= 0 ||
          !/^[A-Za-z]{3}$/.test(raw.currency || '')) return null
      return {percent:raw.usage_percentage,limit:raw.initial_budget,currency:raw.currency.toUpperCase(),reset:raw.reset_at || null}
    }
    function collect(value, depth) {
      if (depth > 64) throw new Error('Subscription record too deep.')
      if (!value || typeof value !== 'object') return
      if (value.budget) {
        var pair = [budget(value.budget.api_budget),budget(value.budget.vibe_budget)]
        if (pair.some(Boolean)) found.set(JSON.stringify(pair),pair)
      }
      for (var child of Object.values(value)) collect(child,depth+1)
    }
    cursor = 0
    while (cursor < stream.length) {
      var newline = stream.indexOf('\n',cursor); if (newline < 0) newline = stream.length
      var row = stream.slice(cursor,newline), match = /^[0-9a-f]+:/i.exec(row)
      if (!match) { cursor = newline+1; continue }
      var body = row.slice(match[0].length)
      if (/^[TAOoUSsLlGgMmV]/.test(body)) {
        var length = /^[TAOoUSsLlGgMmV]([0-9a-f]+),/i.exec(body)
        if (!length) throw new Error('Invalid Flight length.')
        cursor += match[0].length+length[0].length+parseInt(length[1],16)
        if (cursor > stream.length) throw new Error('Incomplete Flight record.')
        continue
      }
      if (/^[\[{]/.test(body)) {
        var text = decodeURIComponent(Array.from(body,function(c){return '%'+c.charCodeAt(0).toString(16).padStart(2,'0')}).join(''))
        collect(JSON.parse(text),0)
      }
      cursor = newline+1
    }
    if (found.size !== 1) throw new Error('Subscription budgets absent or ambiguous.')
    return found.values().next().value
  }

  var EXPIRED = "Session expired. Update MISTRAL_COOKIE with fresh cookies from admin.mistral.ai."

  // The host does not follow redirects, so an expired ory session arrives as
  // a 3xx pointing at the Ory login flow.
  function isLoginRedirect(resp) {
    if (!resp || resp.status < 300 || resp.status > 399) return false
    var headers = resp.headers || {}
    var location = headers.location || headers.Location
    return typeof location === 'string' &&
      /^(?:https:)?\/\/auth\.mistral\.ai(?::443)?\/self-service\/login(?:[\/?#]|$)/i.test(location.trim())
  }

  function isSessionRejection(resp) {
    return resp.status === 401 || resp.status === 403 || isLoginRedirect(resp)
  }

  function optionalAllowances(ctx, headers, cookie, csrf, lines, haveBilling, rejection) {
    var hasVibe = false
    var hasBudget = false
    try {
      var page = ctx.host.http.request({method:'GET',url:BASE_URL+'/subscription',headers:headers,timeoutMs:3000})
      if (isSessionRejection(page)) rejection.seen = true
      if (page.status === 200) subscriptionBudgets(page.bodyText).forEach(function(b,index){
        if (!b) return
        var used = b.limit*b.percent/100
        if (!Number.isFinite(used)) return
        var reset = ctx.util.toIso(b.reset)
        lines.push(ctx.line.progress({label:index?'Monthly Plan':'Included API',used:b.percent,limit:100,
          format:{kind:'percent'},resetsAt:reset || undefined,
          detail:b.currency+' '+used.toFixed(2)+' / '+b.limit.toFixed(2)}))
        hasBudget = true
        if (index) hasVibe = true
      })
    } catch (_) {}
    // Only reach the separate console origin once Admin returned usable data.
    if (!hasVibe && csrf && (haveBilling || hasBudget)) try {
      var minimal = cookie.split(';').map(function(p){return p.trim()}).filter(function(p){return /^(csrftoken|ory_session_[^=]+)=/.test(p)}).join('; ')
      var url = 'https://console.mistral.ai/api-ui/trpc/billing.vibeUsage?batch=1&input='+encodeURIComponent(JSON.stringify({'0':{json:null,meta:{values:['undefined'],v:1}}}))
      var resp = ctx.host.http.request({method:'GET',url:url,headers:{Cookie:minimal,'X-CSRFTOKEN':csrf,Accept:'application/json'},timeoutMs:2000})
      if (isSessionRejection(resp)) rejection.seen = true
      var vibe = resp.status===200 ? ctx.util.tryParseJson(resp.bodyText)?.[0]?.result?.data?.json : null
      if (typeof vibe?.usage_percentage==='number' && vibe.usage_percentage>=0 && vibe.usage_percentage<=100)
        lines.push(ctx.line.progress({label:'Monthly Plan',used:vibe.usage_percentage,limit:100,format:{kind:'percent'},resetsAt:ctx.util.toIso(vibe.reset_at) || undefined}))
    } catch (_) {}
    try {
      var credits = ctx.util.requestJson({method:'GET',url:BASE_URL+'/api/billing/credits',headers:headers,timeoutMs:2000})
      var data = credits.json
      if (isSessionRejection(credits.resp)) rejection.seen = true
      if (credits.resp.status!==200 || typeof data?.wallet_amount!=='number' || !/^[A-Za-z]{3}$/.test(data.currency || '')) return
      var values = [data.wallet_amount,data.credit_notes_amount ?? 0,data.ongoing_usage_balance ?? 0]
      if (!values.every(function(n){return typeof n==='number'&&Number.isFinite(n)})) return
      var amount = values[0]+values[1]-values[2]
      if (Number.isFinite(amount)) lines.push(ctx.line.text({label:'Credit balance',value:data.currency.toUpperCase()+' '+amount.toFixed(2)}))
    } catch (_) {}
  }

  function billingLines(ctx, billing) {
    var prices = buildPriceIndex(billing.prices)
    var currency = billing.currency || "EUR"
    var symbol = billing.currency_symbol || "€"

    var totalCost = 0
    var completeCost = true
    var totalInput = 0
    var totalOutput = 0

    var completions = [billing.completion, billing.chat, billing.vibe_code && billing.vibe_code.completion]
    for (var c = 0; c < completions.length; c++) {
      if (!completions[c] || !completions[c].models) continue
      var r = aggregateModels(completions[c].models, prices)
      totalCost += r.cost; totalInput += r.inputTokens; totalOutput += r.outputTokens
      completeCost = completeCost && r.complete
    }

    var extras = [billing.ocr, billing.connectors, billing.audio]
    for (var i = 0; i < extras.length; i++) {
      if (extras[i] && extras[i].models) {
        var extra = aggregateModels(extras[i].models, prices, false)
        totalCost += extra.cost
        completeCost = completeCost && extra.complete
      }
    }

    if (billing.libraries_api) {
      var lib = billing.libraries_api
      for (var category of [lib.pages, lib.tokens]) {
        var extra = aggregateModels(category && category.models, prices, false)
        totalCost += extra.cost
        completeCost = completeCost && extra.complete
      }
    }

    if (billing.fine_tuning) for (var category of [billing.fine_tuning.training, billing.fine_tuning.storage]) {
      var extra = aggregateModels(category, prices, false)
      totalCost += extra.cost
      completeCost = completeCost && extra.complete
    }
    if (!Number.isFinite(totalCost)) throw new Error('Invalid Mistral billing total.')
    var costStr = symbol + totalCost.toFixed(4) + (completeCost ? "" : "+") + " this month (" + currency + ")"
    var tokenDetail = totalInput + " in / " + totalOutput + " out tokens"

    var lines = [
      ctx.line.text({ label: "Monthly spend", value: costStr,
        subtitle: completeCost ? undefined : "Partial total: some billing rows have no matching price." }),
      ctx.line.text({ label: "Tokens", value: tokenDetail }),
    ]
    return lines
  }

  function hasBillingData(billing) {
    var categories = [billing.completion, billing.chat, billing.vibe_code && billing.vibe_code.completion,
      billing.ocr, billing.connectors, billing.audio,
      billing.libraries_api && billing.libraries_api.pages, billing.libraries_api && billing.libraries_api.tokens]
    if (categories.some(function(c){return c && c.models != null})) return true
    var ft = billing.fine_tuning
    if (ft && (ft.training != null || ft.storage != null)) return true
    return billing.start_date != null && billing.end_date != null && billing.prices != null
  }

  function probe(ctx) {
    var cookieHeader = getCookieHeader(ctx)
    var csrf = extractCsrf(cookieHeader)
    var my = currentMonthYear()

    var headers = {
      "Cookie": cookieHeader,
      "Accept": "*/*",
      "Origin": BASE_URL,
      "Referer": BASE_URL + "/organization/usage",
      "User-Agent": USER_AGENT,
    }
    if (csrf) headers["X-CSRFTOKEN"] = csrf

    var usageUrl = BASE_URL + "/api/billing/v2/usage?month=" + my.month + "&year=" + my.year
    var result = ctx.util.requestJson({
      method: "GET",
      url: usageUrl,
      headers: headers,
      timeoutMs: 20000,
    })

    if (isSessionRejection(result.resp)) throw EXPIRED
    var status = result.resp.status
    var billing = result.json
    var billingFailure = null
    if (status < 200 || status >= 300) {
      // Missing or broken billing endpoints must not hide allowances from the same session.
      if (status === 404 || status === 410 || (status >= 500 && status <= 599)) billingFailure = "Mistral API returned HTTP " + status + "."
      else throw "Mistral API returned HTTP " + status + "."
    }
    var lines = null
    if (!billingFailure) {
      // An unrelated successful JSON response does not establish zero billing usage.
      try {
        if (billing && typeof billing === 'object' && !Array.isArray(billing) && hasBillingData(billing)) lines = billingLines(ctx, billing)
      } catch (e) {
        ctx.host.log.warn("Mistral billing rows unreadable: " + String(e))
      }
      if (!lines) billingFailure = "Could not parse Mistral billing response."
    }

    if (billingFailure) {
      var rejection = {seen: false}
      var partial = []
      optionalAllowances(ctx, headers, cookieHeader, csrf, partial, false, rejection)
      if (!partial.length) throw rejection.seen ? EXPIRED : billingFailure
      partial.unshift(ctx.line.text({label: "Monthly spend", value: "Unavailable", subtitle: "Detailed usage unavailable."}))
      return { source: 'web', lines: partial }
    }

    optionalAllowances(ctx, headers, cookieHeader, csrf, lines, true, {seen: false})

    return { source:'web', lines: lines }
  }

  globalThis.__openusage_plugin = { id: "mistral", probe: probe }
})()
