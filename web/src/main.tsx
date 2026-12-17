import { createRoot } from "react-dom/client";
import App from "./App";
import { tokenFromHash } from "./format";
import "./styles.css";

// The easy mode (--local) prints a link like  http://127.0.0.1:8080/#token=...
// A "#..." part is never sent to the server. Read it once, then remove it from the address bar.
const initialToken = tokenFromHash(location.hash);
if (initialToken) history.replaceState(null, "", location.pathname + location.search);

createRoot(document.getElementById("root")!).render(<App initialToken={initialToken} />);
