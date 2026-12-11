// `CameraView` (our catalog): reserves the self-view's rectangle in a corner
// of the screen while its surface is open. It draws nothing in the surface:
// the page's one self-view tile frames the rectangle (./index.ts), and the
// screen app shows the camera preview in it. No URL and no pixels pass
// through the page.
import { A2uiLitElement } from "@a2ui/lit";
import { nothing, type PropertyValues } from "lit";
import { claim, type Spec } from "./index";

export class EchoCameraView extends A2uiLitElement {
    static tagName = "echo-camera-view";

    private get props(): Partial<Spec> | undefined {
        return this.controller?.props as Partial<Spec> | undefined;
    }

    protected updated(changed: PropertyValues): void {
        super.updated(changed);
        const props = this.props;
        claim(
            this,
            props?.corner && props.size
                ? { corner: props.corner, size: props.size }
                : undefined,
        );
    }

    disconnectedCallback(): void {
        super.disconnectedCallback();
        claim(this, undefined);
    }

    render() {
        return nothing;
    }
}
