import { expect, test } from "bun:test";
import type { FileDiffMetadata } from "@pierre/diffs";
import { renderToStaticMarkup } from "react-dom/server";
import { IReviewService } from "~/modules/review/review-service";
import { ServiceCollection, ServicesProvider } from "~/shared/state/service";
import { type State, store } from "~/shared/state/state";
import { GuideList } from "./Guide";

const N = 3000;

/** `N` changed files, and how many times the list's files were read. */
function filesCounted(type: (i: number) => FileDiffMetadata["type"]) {
  const plain = Array.from({ length: N }, (_, i) => ({ name: `src/${i}.ts`, type: type(i), hunks: [] }));
  const reads = { n: 0 };
  const files = new Proxy(plain, {
    get(target, key, receiver) {
      if (typeof key === "string" && /^\d+$/.test(key)) reads.n++;
      return Reflect.get(target, key, receiver);
    },
  }) as unknown as FileDiffMetadata[];
  return { files, reads };
}

function draw(files: FileDiffMetadata[]) {
  const guide = [{ title: "All of it", why: "", files: files.map((f) => f.name) }];
  store.set({ files, data: { guide } as unknown as State["data"] });
  const services = new ServiceCollection();
  services.set(IReviewService, {} as never);
  return renderToStaticMarkup(
    <ServicesProvider services={services}>
      <GuideList paths={guide[0]?.files ?? []} />
    </ServicesProvider>,
  );
}

test("a guide of 3,000 files is drawn going over the files a few times, not once for each row", () => {
  const { files, reads } = filesCounted(() => "change");
  const html = draw(files);
  expect(html.match(/data-path=/g)?.length).toBe(N);
  expect(reads.n).toBeLessThan(10 * N);
});

test("the letter column is there only when a file was added, deleted or renamed", () => {
  const withNew = draw(filesCounted((i) => (i === N - 1 ? "new" : "change")).files);
  expect(withNew).toContain(">A</span>");
  expect(withNew.match(/w-2 shrink-0 text-center/g)?.length).toBe(N);
  expect(draw(filesCounted(() => "change").files)).not.toContain("w-2 shrink-0 text-center");
});
