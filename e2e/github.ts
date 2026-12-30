// GitHub as a test nit sees it: pull request #7 of the test's repository under acme, its review
// threads, and the pull requests waiting on you. It answers the calls nit makes and nothing more;
// tests change its state directly, and what nit posts lands in `threads`.

import { createServer, type IncomingMessage, type ServerResponse } from "node:http";

export interface Thread {
  id: string;
  path: string;
  line: number | null;
  side?: "LEFT" | "RIGHT";
  startLine?: number | null;
  body: string;
  author?: string;
  resolved?: boolean;
  outdated?: boolean;
  file?: boolean;
}

export interface Waiting {
  /** What its author wrote. */
  body?: string;
  number: number;
  /** `acme/name`; one nit has no clone of, when left out. */
  repo?: string;
  title: string;
}

export interface FakeGitHub {
  url: string;
  /** The pull request's newest commit; nit compares it with the checkout. */
  head: string;
  /** Whether the pull request is open. A branch's list has only open ones, as nit asks for it. */
  prState: "OPEN" | "MERGED";
  /** Where the repository's main is, which nit asks before fetching it. */
  main: string;
  threads: Thread[];
  waiting: Waiting[];
  /** When set, every call answers 503. */
  down: boolean;
  /** When set, a review is refused with these words, as GitHub refuses one it won't take. */
  refuseReview: string | null;
  /** When set, the comments are taken and the verdict is refused with these words. */
  refuseVerdict: string | null;
  /** When set, a review waits here before it is published. */
  holdReview: Promise<void> | null;
  /** Every question about the pull request waits for this. */
  holdRead: Promise<void> | null;
  /** The reviews published. */
  reviews: { event: string; body: string | null }[];
  /** The names of its checks that failed. */
  failedChecks: string[];
  /** The pull request's title. */
  title: string;
  /** Its description, as its author wrote it. */
  description: string;
  reset(head: string, main: string): void;
  close(): Promise<void>;
}

const TITLE = "Totals round to cents";
const page = { hasNextPage: false, endCursor: null };

const failedCheck = (name: string) => ({
  __typename: "CheckRun",
  name,
  status: "COMPLETED",
  conclusion: "FAILURE",
  detailsUrl: "https://github.com/acme/shop/actions",
  title: null,
  annotations: { nodes: [] },
});

function threadNode(t: Thread) {
  return {
    id: t.id,
    isResolved: t.resolved ?? false,
    isOutdated: t.outdated ?? false,
    path: t.path,
    line: t.line,
    startLine: t.startLine ?? null,
    diffSide: t.side ?? "RIGHT",
    subjectType: t.file ? "FILE" : "LINE",
    comments: {
      pageInfo: page,
      nodes: [
        {
          id: `${t.id}-c`,
          body: t.body,
          createdAt: "2026-11-20T10:00:00Z",
          url: `https://github.com/acme/shop/pull/7#${t.id}`,
          author: { login: t.author ?? "ann", avatarUrl: "" },
        },
      ],
    },
  };
}

export async function startGitHub(): Promise<FakeGitHub> {
  let made = 0;
  const state = {
    head: "",
    main: "",
    prState: "OPEN" as "OPEN" | "MERGED",
    threads: [] as Thread[],
    waiting: [] as Waiting[],
    down: false,
    refuseReview: null as string | null,
    refuseVerdict: null as string | null,
    holdReview: null as Promise<void> | null,
    holdRead: null as Promise<void> | null,
    reviews: [] as { event: string; body: string | null }[],
    failedChecks: [] as string[],
    title: TITLE,
    description: "",
  };

  const reviewUrl = () => `https://github.com/acme/shop/pull/7#review-${state.reviews.length}`;

  const graphql = (query: string, variables: Record<string, unknown>) => {
    const pr = (fields: object) => ({ data: { repository: { pullRequest: fields } } });
    if (query.trimStart().startsWith("mutation")) {
      const name = query.match(/(\w+)\(input/)?.[1] ?? "unknown";
      if (name === "addPullRequestReviewThread") {
        const { input } = variables as {
          input: {
            path: string;
            line?: number;
            side?: "LEFT" | "RIGHT";
            startLine?: number;
            body: string;
            subjectType?: string;
          };
        };
        state.threads.push({
          id: `posted-${++made}`,
          path: input.path,
          line: input.line ?? null,
          ...(input.side !== undefined ? { side: input.side } : {}),
          ...(input.startLine !== undefined ? { startLine: input.startLine } : {}),
          body: input.body,
          author: "me",
          file: input.subjectType === "FILE",
        });
        return { data: { addPullRequestReviewThread: { thread: { id: `posted-${made}` } } } };
      }
      if (name === "addPullRequestReview" && state.refuseReview)
        return { data: { addPullRequestReview: null }, errors: [{ message: state.refuseReview }] };
      if (name === "addPullRequestReview")
        return { data: { addPullRequestReview: { pullRequestReview: { id: "review-1" } } } };
      if (name === "submitPullRequestReview" && state.refuseVerdict)
        return { data: { submitPullRequestReview: null }, errors: [{ message: state.refuseVerdict }] };
      if (name === "submitPullRequestReview") {
        const { event, body } = variables as { event: string; body?: string | null };
        state.reviews.push({ event, body: body ?? null });
        return { data: { submitPullRequestReview: { pullRequestReview: { url: reviewUrl() } } } };
      }
      const { id } = variables;
      return { data: { [name]: { thread: { id }, comment: { id: "c" } } } };
    }
    if (query.includes("states: PENDING")) return pr({ reviews: { nodes: [] } });
    if (query.includes("viewerViewedState"))
      return pr({ headRefOid: state.head, files: { pageInfo: page, nodes: [] } });
    if (query.includes("reviewThreads"))
      return pr({ reviewThreads: { pageInfo: page, nodes: state.threads.map(threadNode) } });
    if (query.includes("statusCheckRollup"))
      return pr({
        title: state.title,
        state: state.prState,
        body: state.description,
        headRefOid: state.head,
        baseRefName: "main",
        isDraft: false,
        createdAt: "2026-11-01T00:00:00Z",
        author: { login: "ann", avatarUrl: "" },
        reviewDecision: "REVIEW_REQUIRED",
        mine: {
          nodes: state.reviews.length
            ? [{ state: "COMMENTED", submittedAt: "2026-11-30T00:00:00Z", url: reviewUrl() }]
            : [],
        },
        commits: {
          nodes: [{ commit: { statusCheckRollup: { contexts: { nodes: state.failedChecks.map(failedCheck) } } } }],
        },
      });
    if (query.includes("search(")) return { data: { search: { nodes: [] } } };
    if (query.includes("viewer"))
      return {
        data: {
          viewer: { login: "me" },
          repository: {
            pullRequest: {
              id: "PR_7",
              number: 7,
              title: state.title,
              url: "https://github.com/acme/shop/pull/7",
              state: state.prState,
              headRefOid: state.head,
            },
          },
        },
      };
    return { data: {} };
  };

  const rest = (path: string): [number, unknown] => {
    if (/^\/repos\/[\w.-]+\/[\w.-]+\/pulls\?/.test(path)) return [200, state.prState === "OPEN" ? [{ number: 7 }] : []];
    const commit = /^\/repos\/[\w.-]+\/[\w.-]+\/commits\/(\w+)\/pulls/.exec(path);
    if (commit)
      return commit[1] === state.head
        ? [200, [{ number: 7, head: { label: "acme:feat" } }]]
        : [422, { message: `No commit found for SHA: ${commit[1]}` }];
    const pull = /^\/repos\/([\w.-]+\/[\w.-]+)\/pulls\/7(?:$|\?)/.exec(path);
    if (pull)
      return [
        200,
        {
          number: 7,
          title: state.title,
          state: "open",
          html_url: `https://github.com/${pull[1]}/pull/7`,
          merged_at: null,
          head: {
            ref: "feat",
            sha: state.head,
            repo: {
              full_name: pull[1],
              clone_url: `https://github.com/${pull[1]}.git`,
              ssh_url: `git@github.com:${pull[1]}.git`,
            },
          },
          base: { ref: "main" },
        },
      ];
    if (/^\/repos\/[\w.-]+\/[\w.-]+\/git\/ref\/heads\/main$/.test(path)) return [200, { object: { sha: state.main } }];
    if (path.startsWith("/search/issues")) {
      return [
        200,
        {
          items: state.waiting.map((w) => ({
            repository_url: `https://api.github.com/repos/${w.repo ?? "acme/shop"}`,
            number: w.number,
            title: w.title,
            html_url: `https://github.com/${w.repo ?? "acme/shop"}/pull/${w.number}`,
            user: { login: "ann" },
            updated_at: "2026-11-30T00:00:00Z",
            draft: false,
            body: w.body ?? null,
          })),
        },
      ];
    }
    return [200, []];
  };

  const answer = (res: ServerResponse, status: number, body: unknown) => {
    res.writeHead(status, { "content-type": "application/json" });
    res.end(JSON.stringify(body));
  };

  const server = createServer(async (req: IncomingMessage, res) => {
    let text = "";
    for await (const chunk of req) text += chunk;
    if (state.down) return answer(res, 503, { message: "Service unavailable" });
    if (req.method === "POST") {
      const { query, variables } = JSON.parse(text);
      if (!query.includes("mutation")) await state.holdRead;
      if (query.includes("submitPullRequestReview")) await state.holdReview;
      return answer(res, 200, graphql(query, variables ?? {}));
    }
    const [status, body] = rest(req.url ?? "/");
    answer(res, status, body);
  });
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const address = server.address();
  const port = typeof address === "object" && address ? address.port : 0;

  return Object.assign(state, {
    url: `http://127.0.0.1:${port}`,
    reset(head: string, main: string) {
      Object.assign(state, {
        head,
        main,
        prState: "OPEN",
        threads: [],
        waiting: [],
        down: false,
        refuseReview: null,
        refuseVerdict: null,
        holdReview: null,
        holdRead: null,
        reviews: [],
        failedChecks: [],
        title: TITLE,
        description: "",
      });
    },
    close: () => new Promise<void>((done) => server.close(() => done())),
  });
}
