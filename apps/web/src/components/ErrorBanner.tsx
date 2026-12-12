import { CircleAlert } from "lucide-react";
import { errorText } from "@/api/errors";
import {
  Alert,
  AlertAction,
  AlertDescription,
  AlertTitle,
} from "@/components/ui/alert";
import { Button } from "@/components/ui/button";

type ErrorBannerProps = {
  error: unknown;
  title?: string;
  onRetry?: () => void;
};

export function ErrorBanner({
  error,
  title = "Request failed",
  onRetry,
}: ErrorBannerProps) {
  return (
    <Alert variant="destructive">
      <CircleAlert aria-hidden />
      <AlertTitle>{title}</AlertTitle>
      <AlertDescription>{errorText(error)}</AlertDescription>
      {onRetry && (
        <AlertAction>
          <Button size="sm" variant="outline" onClick={onRetry}>
            Retry
          </Button>
        </AlertAction>
      )}
    </Alert>
  );
}
