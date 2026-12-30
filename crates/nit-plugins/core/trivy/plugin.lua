-- Vulnerable dependencies, secrets and misconfigurations. Your trivy.yaml and .trivyignore apply.
local nit = require("nit")

nit.plugin {
	name = "trivy",
	version = "1.0.0",
	description = "Vulnerable dependencies, secrets and misconfigurations.",
}

-- Filled by nit from [security] and [security.trivy] before the scanner starts.
local options = nit.options {
	severity = "low",
	scanners = { "vuln", "secret", "misconfig" },
}

local SEVERITIES = {
	low = { "CRITICAL", "HIGH", "MEDIUM", "LOW" },
	medium = { "CRITICAL", "HIGH", "MEDIUM" },
	high = { "CRITICAL", "HIGH" },
	critical = { "CRITICAL" },
}

nit.scanner("trivy", {
	title = "Trivy",
	about = "Vulnerable dependencies, secrets and misconfigurations. Your trivy.yaml and .trivyignore apply.",
	program = "trivy",
	args = function()
		local severity = SEVERITIES[tostring(options.severity):lower()] or SEVERITIES.low
		return {
			"fs",
			"--format",
			"sarif",
			"--quiet",
			"--scanners",
			table.concat(options.scanners, ","),
			"--severity",
			table.concat(severity, ","),
			".",
		}
	end,
	install = {
		macos = "brew install trivy",
		linux = "curl -sfL https://raw.githubusercontent.com/aquasecurity/trivy/main/contrib/install.sh | sudo sh -s -- -b /usr/local/bin",
	},
	link = "https://trivy.dev/docs/latest/getting-started/installation/",
})
