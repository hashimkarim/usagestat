const {test} = require('node:test');
const assert = require('node:assert/strict');
const {load, metric, response} = require('./provider-sync-harness.cjs');

function mistral(billing) {
  return load('mistral', {provider: {cookieHeader: 'session=fixture'}, request: req =>
    req.url.includes('/api/billing/v2/usage?') ? response(billing) : response({}, 404)}).probe();
}

test('Mistral prices event type, region and tier separately, including fine-tuning', () => {
  const row = (event_type, value, extra = {}) => ({event_type, value, billing_metric: 'shared', billing_group: 'model', ...extra});
  const rate = (event, price, extra = {}) => ({...row(event, 0, extra), price});
  const eu = {api_zone: 'eu', service_tier: 'standard'};
  const result = mistral({currency: 'EUR', currency_symbol: '€',
    completion: {models: {model: {input: [row('input_tokens', 100, {...eu, value_paid: 10})], output: [row('output_tokens', 5, eu)]}}},
    audio: {models: {model: {input: [row('seconds', 3)]}}},
    fine_tuning: {training: {model: {input: [row('training', 2)]}}, storage: {model: {input: [row('storage', 4)]}}},
    prices: [rate('input_tokens', '0.1', eu), rate('output_tokens', '0.2', eu), rate('seconds', '1'),
      rate('training', '0.3'), rate('storage', '0.05'),
      rate('input_tokens', '90', {api_zone: 'us', service_tier: 'standard'}),
      rate('input_tokens', '80', {api_zone: 'eu', service_tier: 'priority'})],
  });
  assert.equal(metric(result, 'Monthly spend').value, '€5.8000 this month (EUR)');
  assert.equal(metric(result, 'Tokens').value, '100 in / 5 out tokens');
});

test('Mistral only falls back to an unqualified price for the same event and preserves free rows', () => {
  const entry = {event_type: 'input_tokens', billing_metric: 'tokens', billing_group: 'model', api_zone: 'eu', service_tier: 'standard', value: 10};
  const price = {event_type: 'input_tokens', billing_metric: 'tokens', billing_group: 'model', price: '0'};
  const billing = {completion: {models: {model: {input: [entry]}}}, prices: [price]};
  assert.equal(metric(mistral(billing), 'Monthly spend').value, '€0.0000 this month (EUR)');
  billing.prices = [{...price, event_type: 'seconds', price: '100'}, {...price, api_zone: 'us', price: '50'}];
  const partial = metric(mistral(billing), 'Monthly spend');
  assert.equal(partial.value, '€0.0000+ this month (EUR)');
  assert.match(partial.subtitle, /no matching price/);
});

test('Z.ai distinguishes unavailable plan quotas while retaining recognized windows', () => {
  for (const limits of [[], [{type: 'NEW_LIMIT'}], [{type: 'TOKENS_LIMIT', percentage: 25, unit: 3, number: 5}, {type: 'NEW_LIMIT'}]]) {
    const result = load('zai', {provider: {apiKey: 'fixture'}, request: req => response({code: 200, data:
      req.url.includes('/quota/limit') ? {limits} : []})}).probe();
    assert.equal(metric(result, limits.length > 1 ? 'Additional quota' : 'Coding Plan usage').value, 'Unavailable');
    assert.equal(result.lines.filter(line => line.type === 'progress').length, limits.length > 1 ? 1 : 0);
    if (limits.length > 1) assert.equal(metric(result, 'Session').used, 25);
  }
});
