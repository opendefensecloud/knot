import { useLocation } from "react-router-dom";

/** Renders the router's current path and query for assertions. */
export function LocationProbe() {
  const { pathname, search } = useLocation();
  return <div data-testid="location">{pathname + search}</div>;
}
