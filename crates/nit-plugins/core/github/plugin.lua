-- GitHub as a forge: pull requests, review threads, viewed marks and security alerts.
local nit = require("nit")

nit.plugin {
	name = "github",
	version = "1.0.0",
	description = "GitHub pull requests, review threads, viewed marks and security alerts.",
	permissions = { "http" },
}

-- nit fills `token` from your GitHub sign-in before the plugin starts, and `api` and `rest` only
-- for a stand-in GitHub (the browser tests); empty, they are the remote host's own.
local options = nit.options {
	token = "",
	api = "",
	rest = "",
}

nit.forge("github", {
	title = "GitHub",
	hosts = { "github.com" },
	-- Its methods are its callbacks below. Reading the pull request, posting a review and replying
	-- are still nit's own GitHub code.
	events = { "comment", "approve", "request_changes" },
	-- GitHub's viewed state is a GraphQL tri-state per file.
	viewed = "graphql",
}, {
	resolve_thread = function(ctx, args)
		local api = require("github.api")
		local query
		if args.resolved then
			query = "mutation($id: ID!) { resolveReviewThread(input: { threadId: $id }) { thread { id } } }"
		else
			query = "mutation($id: ID!) { unresolveReviewThread(input: { threadId: $id }) { thread { id } } }"
		end
		api.graphql(ctx, options, query, { id = args.thread_id })
		return { ok = true }
	end,
	viewed_marks = function(ctx, args)
		local api = require("github.api")
		if args.action == "read" then
			local query = [[
				query($owner: String!, $name: String!, $number: Int!, $cursor: String) {
					repository(owner: $owner, name: $name) {
						pullRequest(number: $number) {
							headRefOid
							files(first: 100, after: $cursor) {
								pageInfo { hasNextPage endCursor }
								nodes { path viewerViewedState }
							}
						}
					}
				}
			]]
			local files = {}
			local head = nil
			local cursor = nil
			while true do
				local data = api.graphql(ctx, options, query, {
					owner = args.owner,
					name = args.name,
					number = args.number,
					cursor = cursor,
				})
				local pr = data.repository.pullRequest
				if head ~= nil and head ~= pr.headRefOid then
					error(nit.error("failed", "the pull request moved on"))
				end
				head = pr.headRefOid
				local connection = pr.files
				if not connection then
					break
				end
				for _, node in ipairs(connection.nodes or {}) do
					if node and node.path then
						files[node.path] = node.viewerViewedState
					end
				end
				local info = connection.pageInfo
				local next_cursor = info and info.endCursor
				if not info or not info.hasNextPage or next_cursor == nil or next_cursor == cursor then
					break
				end
				cursor = next_cursor
			end
			return { pr = args.pr, viewer = args.viewer, head = head, files = files }
		end
		if args.action ~= "set" then
			error(nit.error("invalid", "viewed_marks action must be \"read\" or \"set\""))
		end
		local paths = args.paths or {}
		if #paths == 0 then
			return { ok = true }
		end
		local field = args.viewed and "markFileAsViewed" or "unmarkFileAsViewed"
		local takes = { "$pr: ID!" }
		local marks = {}
		local variables = { pr = args.pr }
		for i, path in ipairs(paths) do
			table.insert(takes, "$p" .. i .. ": String!")
			table.insert(
				marks,
				"m" .. i .. ": " .. field .. "(input: { pullRequestId: $pr, path: $p" .. i .. " }) { clientMutationId }"
			)
			variables["p" .. i] = path
		end
		local query = "mutation(" .. table.concat(takes, ", ") .. ") { " .. table.concat(marks, " ") .. " }"
		api.graphql(ctx, options, query, variables)
		return { ok = true }
	end,
	security_alerts = function(ctx, args)
		return require("github.api").alerts(ctx, options, args)
	end,
})
