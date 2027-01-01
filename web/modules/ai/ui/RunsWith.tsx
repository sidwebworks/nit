import { Select } from "~/ui/Select";
import { useReviewRunner } from "./use-runners";

/** What runs AI in this review: its primary account, or another picked for this review alone. */
export function RunsWith() {
  const { value, options, pick } = useReviewRunner();
  if (options.length < 2) return null;
  return (
    <Select bare label="What runs AI in this review" width="max-w-44" value={value} options={options} onChange={pick} />
  );
}
