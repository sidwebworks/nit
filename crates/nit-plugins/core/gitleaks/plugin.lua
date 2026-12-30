-- Secrets in the code. Your .gitleaks.toml and .gitleaksignore apply.
local nit = require("nit")

nit.plugin {
	name = "gitleaks",
	version = "1.0.0",
	description = "Secrets in the code. Your .gitleaks.toml and .gitleaksignore apply.",
}

nit.scanner("gitleaks", {
	title = "Gitleaks",
	about = "Secrets in the code. Your .gitleaks.toml and .gitleaksignore apply.",
	program = "gitleaks",
	args = {
		"dir",
		"--report-format",
		"sarif",
		"--report-path",
		"-",
		"--exit-code",
		"0",
		"--no-banner",
		"--redact",
		"--log-level",
		"error",
		".",
	},
	install = {
		macos = "brew install gitleaks",
	},
	link = "https://github.com/gitleaks/gitleaks#installing",
})
