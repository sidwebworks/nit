-- The registration API a plugin's entry file gets. It only records what the plugin declares.
-- Nit reads this table in the restricted metadata VM and in the worker.

local registry = {
	meta = nil,
	options = nil,
	commands = {},
	checks = {},
	scanners = {},
	forges = {},
}

local nit = {}

function nit.options(defaults)
	if type(defaults) ~= "table" then
		error("nit.options expects a table of defaults", 2)
	end
	registry.options = defaults
	return defaults
end

function nit.plugin(meta)
	if type(meta) ~= "table" then
		error("nit.plugin expects a table", 2)
	end
	registry.meta = meta
	return meta
end

function nit.command(id, a, b)
	local opts, run
	if type(a) == "function" then
		opts, run = {}, a
	else
		opts, run = a, b
	end
	if type(id) ~= "string" or id == "" then
		error("nit.command needs a name", 2)
	end
	if type(opts) ~= "table" then
		error("nit.command options must be a table", 2)
	end
	if type(run) ~= "function" then
		error("nit.command needs a function", 2)
	end
	registry.commands[#registry.commands + 1] = { id = id, opts = opts, run = run }
end

function nit.scanner(id, opts)
	if type(id) ~= "string" or id == "" then
		error("nit.scanner needs a name", 2)
	end
	if type(opts) ~= "table" then
		error("nit.scanner needs a table", 2)
	end
	registry.scanners[#registry.scanners + 1] = { id = id, opts = opts }
end

function nit.forge(id, opts, callbacks)
	if type(id) ~= "string" or id == "" then
		error("nit.forge needs a name", 2)
	end
	if type(opts) ~= "table" then
		error("nit.forge options must be a table", 2)
	end
	if callbacks == nil then callbacks = {} end
	if type(callbacks) ~= "table" then
		error("nit.forge methods must be a table", 2)
	end
	registry.forges[#registry.forges + 1] = { id = id, opts = opts, callbacks = callbacks }
end

function nit.check(id, a, b)
	local opts, run
	if type(a) == "function" then
		opts, run = {}, a
	else
		opts, run = a, b
	end
	if type(id) ~= "string" or id == "" then
		error("nit.check needs a name", 2)
	end
	if type(opts) ~= "table" then
		error("nit.check options must be a table", 2)
	end
	if type(run) ~= "function" then
		error("nit.check needs a function", 2)
	end
	registry.checks[#registry.checks + 1] = { id = id, opts = opts, run = run }
end

return { nit = nit, registry = registry }
