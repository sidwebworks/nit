-- Dependencies with known vulnerabilities, by your Snyk account.
local nit = require("nit")

nit.plugin {
	name = "snyk",
	version = "1.0.0",
	description = "Dependencies with known vulnerabilities, by your Snyk account.",
}

nit.scanner("snyk", {
	title = "Snyk",
	about = "Dependencies with known vulnerabilities, by your Snyk account.",
	program = "snyk",
	args = { "test", "--sarif" },
	install = "npm install -g snyk",
	link = "https://docs.snyk.io/snyk-cli/install-or-update-the-snyk-cli",
})
