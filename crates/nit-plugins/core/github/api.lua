-- GitHub's GraphQL and REST endpoints for the bundled GitHub forge plugin.
local nit = require("nit")
local M = {}

local function host_of(ctx)
	local remote = ctx:remote()
	return (remote and remote.host) or "github.com"
end

local function graphql_endpoint(host)
	if host == "github.com" then
		return "https://api.github.com/graphql"
	end
	return "https://" .. host .. "/api/graphql"
end

local function rest_base(host)
	if host == "github.com" then
		return "https://api.github.com"
	end
	return "https://" .. host .. "/api/v3"
end

-- Your sign-in and GitHub's addresses are options nit fills: never a method's arguments.
local function token_of(options)
	local token = options.token
	if not token or token == "" then
		error(nit.error("signed_out", "Not signed in to GitHub."))
	end
	return token
end

local function message_of(ctx, response)
	if response.error then
		return response.error
	end
	if response.body and response.body ~= "" then
		local ok, decoded = pcall(function() return ctx:json_decode(response.body) end)
		if ok and type(decoded) == "table" and decoded.message then
			return tostring(decoded.message)
		end
		return response.body
	end
	return "GitHub answered " .. tostring(response.status)
end

-- GitHub's refusal as the kind nit shows the same way for every plugin, and raised.
local function refused(ctx, response)
	local message = message_of(ctx, response)
	local status = response.status or 0
	local headers = response.headers or {}
	local wait = tonumber(headers["retry-after"])
	if status == 0 then
		error(nit.error("offline", message))
	elseif status == 401 then
		error(nit.error("signed_out", message))
	elseif status == 429 or (status == 403 and (headers["x-ratelimit-remaining"] == "0" or wait ~= nil)) then
		error(nit.error("rate_limited", message, { retry_after = wait }))
	elseif status == 403 then
		error(nit.error("forbidden", message))
	elseif status == 404 then
		error(nit.error("not_found", message))
	elseif status >= 500 then
		error(nit.error("unavailable", message))
	end
	error(nit.error("failed", message))
end

-- A GraphQL query or mutation, answered with its `data`. A refusal is raised as its kind.
function M.graphql(ctx, options, query, variables)
	local host = host_of(ctx)
	local token = token_of(options)
	local url = options.api
	if not url or url == "" then
		url = graphql_endpoint(host)
	end
	local response = ctx:http(url, {
		method = "POST",
		headers = {
			["Authorization"] = "token " .. token,
			["Content-Type"] = "application/json",
			["Accept"] = "application/json",
		},
		body = ctx:json_encode({ query = query, variables = variables or {} }),
	})
	if not response.ok then
		refused(ctx, response)
	end
	local answer = ctx:json_decode(response.body)
	if answer.errors and answer.errors[1] then
		local first = answer.errors[1]
		if first.type == "RATE_LIMITED" then
			error(nit.error("rate_limited", first.message or "GitHub's rate limit"))
		elseif first.type == "NOT_FOUND" then
			error(nit.error("not_found", first.message or "GitHub found nothing"))
		elseif first.type == "FORBIDDEN" then
			error(nit.error("forbidden", first.message or "GitHub refused the request"))
		end
		error(nit.error("failed", first.message or "GitHub refused the request"))
	end
	return answer.data or {}
end

-- A REST read, answered as it came: a refusal is what the caller makes of it.
local function rest(ctx, options, path)
	local host = host_of(ctx)
	local token = token_of(options)
	local base = options.rest
	if not base or base == "" then
		base = rest_base(host)
	end
	return ctx:http(base .. path, {
		headers = {
			["Authorization"] = "token " .. token,
			["Accept"] = "application/vnd.github+json",
			["User-Agent"] = "nit",
		},
	})
end

local function trim(value)
	if type(value) ~= "string" then
		return nil
	end
	local text = value:match("^%s*(.-)%s*$")
	if text == "" then
		return nil
	end
	return text
end

local function level(word)
	if not word then
		return nil
	end
	local lower = string.lower(word)
	if lower == "critical" then
		return "critical"
	elseif lower == "high" then
		return "high"
	elseif lower == "medium" or lower == "moderate" then
		return "medium"
	elseif lower == "low" then
		return "low"
	end
	return nil
end

local function dependabot_finding(alert)
	local dependency = alert.dependency or {}
	local advisory = alert.security_advisory or {}
	local path = trim(dependency.manifest_path)
	if not path then
		return nil
	end
	local package = dependency.package and trim(dependency.package.name)
	local vulnerability = alert.security_vulnerability or {}
	local severity = level(trim(advisory.severity) or trim(vulnerability.severity)) or "medium"
	local rule = trim(advisory.cve_id) or trim(advisory.ghsa_id)
	if not rule then
		return nil
	end
	local summary = trim(advisory.summary) or rule
	local title = summary
	if package and not string.find(summary, package, 1, true) then
		title = package .. ": " .. summary
	end
	return {
		scanner = "dependabot",
		path = path,
		line = 1,
		["end"] = 1,
		severity = severity,
		rule = rule,
		title = title,
		url = trim(alert.html_url),
	}
end

local function code_scanning_finding(alert)
	local rule = alert.rule or {}
	local instance = alert.most_recent_instance or {}
	local location = instance.location or {}
	local path = trim(location.path)
	if not path then
		return nil
	end
	local line = location.start_line or 1
	if line < 1 then
		line = 1
	end
	local last = location.end_line or line
	if last < line then
		last = line
	end
	local severity = level(trim(rule.security_severity_level))
	if not severity then
		local word = trim(rule.severity)
		if word == "error" then
			severity = "high"
		elseif word == "note" then
			severity = "low"
		elseif word == "none" then
			return nil
		else
			severity = "medium"
		end
	end
	local id = trim(rule.id)
	if not id then
		return nil
	end
	local title = trim(rule.description) or trim(rule.name) or id
	local tool = alert.tool and trim(alert.tool.name)
	if tool then
		title = title .. " (" .. tool .. ")"
	end
	return {
		scanner = "code-scanning",
		path = path,
		line = line,
		["end"] = last,
		severity = severity,
		rule = id,
		title = title,
		url = trim(alert.html_url),
	}
end

local function alerts_from(ctx, response, finding)
	if response.ok then
		local ok, list = pcall(function() return ctx:json_decode(response.body) end)
		if ok and type(list) == "table" then
			local alerts = {}
			for _, alert in ipairs(list) do
				local found = finding(alert)
				if found then
					table.insert(alerts, found)
				end
			end
			return { state = "found", alerts = alerts }
		end
		return { state = "failed", message = "GitHub's answer isn't a list nit can read." }
	end
	local message = message_of(ctx, response)
	local lower = string.lower(message)
	for _, phrase in ipairs({ "disabled", "not enabled", "no analysis found", "must be enabled" }) do
		if string.find(lower, phrase, 1, true) then
			return { state = "disabled", message = message }
		end
	end
	if response.status == 401 or response.status == 403 or response.status == 404 then
		return { state = "no_access", message = message }
	end
	return { state = "failed", message = message }
end

function M.alerts(ctx, options, args)
	local owner = args.owner
	local name = args.name
	local number = args.number
	local dependabot_path = "/repos/" .. owner .. "/" .. name .. "/dependabot/alerts?state=open&per_page=100"
	local code_path = "/repos/" .. owner .. "/" .. name .. "/code-scanning/alerts?state=open&ref=refs/pull/"
		.. tostring(number)
		.. "/merge&per_page=100"
	local dependabot = rest(ctx, options, dependabot_path)
	local code_scanning = rest(ctx, options, code_path)
	return {
		settings = "https://" .. host_of(ctx) .. "/" .. owner .. "/" .. name .. "/settings/security_analysis",
		dependabot = alerts_from(ctx, dependabot, dependabot_finding),
		code_scanning = alerts_from(ctx, code_scanning, code_scanning_finding),
	}
end

return M
