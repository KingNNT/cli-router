import { toast } from "sonner";
import { errorText } from "@/api/errors";

/** Toast for a finished section save. Errors also stay in the page banner. */
export const notifySaved = (what: string) => toast.success(`${what} saved`);
export const notifySaveFailed = (what: string, error: unknown) =>
  toast.error(`${what} not saved`, { description: errorText(error) });
