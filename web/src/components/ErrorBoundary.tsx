import { Component, type ReactNode } from "react";

type Props = {
  children: ReactNode;
  /** Rendered instead of the full-page message, for a boundary around a part
   *  of the page (`null` drops the part silently). */
  fallback?: ReactNode;
  /** Called once with the error that was caught. */
  onError?: (error: Error) => void;
};
type State = { error: Error | null };

export class ErrorBoundary extends Component<Props, State> {
  override state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  override componentDidCatch(error: Error) {
    console.error("UI error boundary caught", error);
    this.props.onError?.(error);
  }

  override render() {
    if (this.state.error) {
      if (this.props.fallback !== undefined) return this.props.fallback;
      return (
        <div role="alert" style={{ padding: 24 }}>
          <h1>Something went wrong</h1>
          <pre style={{ whiteSpace: "pre-wrap" }}>{this.state.error.message}</pre>
        </div>
      );
    }
    return this.props.children;
  }
}
