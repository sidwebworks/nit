-- Dependencies with known vulnerabilities, from your lockfiles.
local nit = require("nit")

nit.plugin {
	name = "osv-scanner",
	version = "1.0.0",
	description = "Dependencies with known vulnerabilities, from your lockfiles.",
}

nit.scanner("osv-scanner", {
	title = "OSV-Scanner",
	about = "Dependencies with known vulnerabilities, from your lockfiles.",
	program = "osv-scanner",
	args = { "scan", "source", "--format", "sarif", "--recursive", "." },
	install = {
		macos = "brew install osv-scanner",
		linux = "go install github.com/google/osv-scanner/v2/cmd/osv-scanner@latest",
	},
	link = "https://google.github.io/osv-scanner/installation/",
	-- No lockfile to read.
	nothing_to_scan = { 128 },
})
