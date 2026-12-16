import TabbedPage from "./common/TabbedPage";
import DeploymentManager from "./DeploymentManager";
import HetznerSsh from "./HetznerSsh";

/** The VPS: its health and the deploy commands, and a terminal on it. */
export default function ServerPage() {
  return (
    <TabbedPage
      tabs={[
        { id: "status", label: "Status & deploy", render: () => <DeploymentManager /> },
        { id: "terminal", label: "Terminal", render: () => <HetznerSsh /> },
      ]}
    />
  );
}
