-- nit's side of a plugin's VM: the `nit` table, the context a command gets, and how its outcome
-- goes back. `raw` holds the Rust functions behind them (worker.rs).
local raw = ...

local ERR = { __tostring = function(e) return `{e.kind}: {e.message}` end }

local function fail(kind: string, message: string)
	error(setmetatable({ kind = kind, message = message }, ERR), 3)
end

nit = {
	plugin = function(spec) return spec end,
	-- `error(nit.error("offline", "Linear didn't answer"))`: a fault nit shows by its kind.
	error = function(kind: string, message: string?, extra: { retry_after: number? }?)
		if not raw.known_kind(kind) then
			fail("invalid", `nit.error: there's no kind "{kind}"`)
		end
		return setmetatable({
			kind = kind,
			message = message or kind,
			retry_after = extra and extra.retry_after,
		}, ERR)
	end,
}

print = function(...)
	local parts = table.pack(...)
	for i = 1, parts.n do parts[i] = tostring(parts[i]) end
	raw.log(nil, "info", table.concat(parts, "\t", 1, parts.n))
end

local LEVELS = { debug = true, info = true, warn = true, error = true }

-- Options are the spec's defaults until Settings saves yours. A secret never reads as its value.
local function options(spec)
	local out = {}
	for _, o in spec.options or {} do
		if type(o) == "table" and o.key and o.type ~= "secret" then out[o.key] = o.default end
	end
	return table.freeze(out)
end

-- What every callback gets, whichever kind it is: who it is, its options, the review, its log,
-- the review's checkout read-only, JSON, and the network and programs as its permissions allow
-- (`ctx:http` and `ctx:exec` throw without them). `run` is the command run its log lines are
-- for; none for a check, a scanner or a forge.
local function base(spec, run: string?)
	return {
		plugin = raw.plugin,
		options = options(spec),
		review = raw.review(),
		log = function(_, level: string, text: string)
			raw.log(run, if LEVELS[level] then level else "info", tostring(text))
		end,
		-- `local text, err = ctx:read("Cargo.toml")`: a path inside the review's checkout.
		read = function(_, path: string) return raw.repo_read(path) end,
		-- Tracked paths, narrow to those starting with `prefix`.
		files = function(_, prefix: string?) return raw.repo_files(prefix) end,
		-- Search tracked files: `{ paths = { "src/**" }, languages = { "rust" }, limit = 200 }`.
		search = function(_, pattern: string, opts) return raw.repo_search(pattern, opts) end,
		-- The origin remote: `{ host, owner, name, url, web }`, or nil when there is none.
		remote = function(_) return raw.repo_remote() end,
		-- JSON for API requests and answers.
		json_encode = function(_, value) return raw.json_encode(value) end,
		json_decode = function(_, text: string) return raw.json_decode(text) end,
		-- Make an HTTP request: needs `permissions = { "http" }`.
		http = function(_, url: string, opts) return raw.http(url, opts) end,
		-- Run a program in the review's checkout: needs `permissions = { "process" }`.
		exec = function(_, program: string, args: { string }?, opts: { cwd: string?, timeout: number?, env: { [string]: string }? }?)
			local code, out, err, why = raw.exec(program, args, opts)
			return { ok = why == nil and code == 0, code = code, stdout = out or "", stderr = err or "", error = why }
		end,
	}
end

-- A command's: the base, and what only a command the person started does.
local function command_context(spec, run: string)
	local ctx = base(spec, run)
	ctx.open_url = function(_, url: string)
		local why = raw.open_url(run, url)
		if why then fail("invalid", why) end
	end
	ctx.sleep = function(_, seconds: number) raw.sleep(seconds) end
	-- Shown in the status bar while it runs; a command that shows progress has no 30 s limit.
	ctx.progress = function(_, fraction: number?, text: string?) raw.progress(run, fraction, text) end
	return ctx
end

-- A check's: the base, and the file being checked.
local function check_context(spec, file)
	local ctx = base(spec, nil)
	ctx.file = file
	-- Search the changed lines (or the whole file with `{ all = true }`): hits are lines.
	ctx.find = function(_, pattern: string, opts: { all: boolean?, limit: number? }?)
		return raw.check_find(pattern, opts)
	end
	ctx.line = function(_, number: number) return raw.check_line(number) end
	ctx.text = function(_) return raw.check_text() end
	-- Report a finding at a line of the file being checked.
	ctx.report = function(_, line: number, message: string)
		raw.check_report(line, tostring(message))
	end
	return ctx
end

-- What a callback threw, as nit reads it: a NitError keeps its kind; anything else has none, and
-- is the plugin's bug.
local function threw(e)
	if getmetatable(e) == ERR then
		return { ok = false, kind = e.kind, message = e.message, retry_after = e.retry_after }
	end
	return { ok = false, message = tostring(e) }
end

local api = {}

-- Calls one method of a forge provider with the forge context and its arguments.
function api.forge_call(spec, id: string, method: string, args)
	local forge
	for _, f in spec.forges or {} do
		if f.id == id then forge = f end
	end
	if not forge then
		return { ok = false, message = `{raw.plugin} has no forge {id}` }
	end
	local callback = forge.methods and forge.methods[method]
	if type(callback) ~= "function" then
		return { ok = false, message = `{raw.plugin} has no forge method {method}` }
	end
	local ok, result = pcall(callback, base(spec, nil), args)
	if not ok then return threw(result) end
	return { ok = true, result = result }
end

-- Runs one scanner's argument function for a scan starting now.
function api.scan_args(spec, id: string)
	local scanner
	for _, s in spec.scanners or {} do
		if s.id == id then scanner = s end
	end
	if not scanner or not scanner.args then
		return { ok = false, message = `{raw.plugin} has no scanner arguments for {id}` }
	end
	local ok, result = pcall(scanner.args, base(spec, nil))
	if not ok then return threw(result) end
	if type(result) ~= "table" then
		return { ok = false, message = `{raw.plugin}'s scanner args for {id} must return a list of words` }
	end
	return { ok = true, args = result }
end

-- Runs one command and says how it went: `{ ok = true }`, or what it threw. A NitError keeps its
-- kind; anything else has none, and is the plugin's bug.
function api.run(spec, id: string, run: string)
	local command
	for _, c in spec.commands or {} do
		if c.id == id then command = c end
	end
	if not command then
		return { ok = false, kind = "invalid", message = `{raw.plugin} has no command {id}` }
	end
	local ok, e = pcall(command.run, command_context(spec, run), nil)
	if ok then return { ok = true } end
	return threw(e)
end

-- Runs one check over the files nit picked for it: one callback for each matching file, in order.
function api.check(spec, id: string)
	local check
	for _, c in spec.checks or {} do
		if c.id == id then check = c end
	end
	if not check then
		return { ok = false, message = `{raw.plugin} has no check {id}` }
	end
	local count = raw.check_count()
	for i = 1, count do
		local file = raw.check_file(i)
		local ok, e = pcall(check.run, check_context(spec, file))
		if not ok then return threw(e) end
	end
	return { ok = true }
end

return api
