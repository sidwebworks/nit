-- Dependencies with known vulnerabilities.
local nit = require("nit")

nit.plugin {
	name = "grype",
	version = "1.0.0",
	description = "Dependencies with known vulnerabilities.",
}

nit.scanner("grype", {
	title = "Grype",
	about = "Dependencies with known vulnerabilities.",
	program = "grype",
	args = { "dir:.", "--output", "sarif", "--quiet" },
	install = {
		macos = "brew install grype",
		linux = "curl -sSfL https://get.anchore.io/grype | sudo sh -s -- -b /usr/local/bin",
	},
	link = "https://github.com/anchore/grype#installation",
})
