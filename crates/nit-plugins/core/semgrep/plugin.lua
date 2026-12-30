-- Insecure code, by your .semgrep.yml or Semgrep's default rules.
local nit = require("nit")

nit.plugin {
	name = "semgrep",
	version = "1.0.0",
	description = "Insecure code, by your .semgrep.yml or Semgrep's default rules.",
}

local OWN_CONFIGS = { ".semgrep.yml", ".semgrep.yaml", ".semgrep" }

nit.scanner("semgrep", {
	title = "Semgrep",
	about = "Insecure code, by your .semgrep.yml or Semgrep's default rules.",
	program = "semgrep",
	args = function(ctx)
		local config = "p/default"
		for _, candidate in ipairs(OWN_CONFIGS) do
			if ctx:read(candidate) then
				config = candidate
				break
			end
		end
		-- Metrics stay off: `--config auto` would need them on.
		return { "scan", "--sarif", "--quiet", "--metrics=off", "--config", config, "." }
	end,
	install = {
		macos = "brew install semgrep",
		linux = "pipx install semgrep",
	},
	link = "https://semgrep.dev/docs/getting-started/quickstart",
})
