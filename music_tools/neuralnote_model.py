"""Build the headless ONNX model from the pinned NeuralNote source assets."""
from __future__ import annotations

import argparse
import json
import subprocess
import tempfile
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

from .neuralnote import model_path

UPSTREAM = "113f0586bcb0c55202e005a989d50858728e78fb"


def build(source: Path, output: Path):
    import numpy as np
    import onnx
    from onnx import TensorProto, helper, numpy_helper
    from onnx.utils import Extractor

    if output.exists():
        raise FileExistsError(output)

    def asset(name):
        return subprocess.check_output(
            ["git", "-C", str(source), "cat-file", "blob", f"{UPSTREAM}:Lib/ModelData/{name}"]
        )

    frontend = onnx.load_model_from_string(asset("features_model.onnx"))
    raw = "model_1/normalized_log_1/mul:0"
    low = "model_1/normalized_log_1/Reshape:0"
    span = "model_1/normalized_log_1/Reshape_1:0"
    for node in frontend.graph.node:
        if node.name == "model_1/normalized_log_1/Shape_2":
            # The log-magnitude tensor and the CQT both have the same shape.
            node.input[0] = raw
    split = Extractor(onnx.shape_inference.infer_shapes(frontend))
    features = split.extract_model([frontend.graph.input[0].name], [raw])
    harmonic_stack = split.extract_model([raw, low, span], [frontend.graph.output[0].name])
    onnx.checker.check_model(features)
    onnx.checker.check_model(harmonic_stack)

    nodes = list(harmonic_stack.graph.node)
    nodes.append(helper.make_node(
        "Transpose", [harmonic_stack.graph.output[0].name], ["channels_first"], perm=[0, 3, 1, 2],
    ))
    weights = list(harmonic_stack.graph.initializer)

    def stages(part, previous):
        description = json.loads(asset(f"cnn_{part}_model.json"))
        for i, layer in enumerate(description["layers"]):
            name = f"{part}_{i}"
            kernel, bias = (np.asarray(w, dtype=np.float32) for w in layer["weights"])
            weights.extend((
                numpy_helper.from_array(kernel.transpose(3, 2, 0, 1).copy(), f"{name}_kernel"),
                numpy_helper.from_array(bias, f"{name}_bias"),
            ))
            nodes.append(helper.make_node(
                "Conv", [previous, f"{name}_kernel", f"{name}_bias"], [f"{name}_conv"],
                auto_pad="SAME_UPPER", strides=[1, layer["strides"]],
            ))
            nodes.append(helper.make_node(
                {"relu": "Relu", "sigmoid": "Sigmoid"}[layer["activation"]],
                [f"{name}_conv"], [name],
            ))
            previous = name
        return previous

    contour = stages("contour", "channels_first")
    note = stages("note", contour)
    onset_input = stages("onset_1", "channels_first")
    nodes.append(helper.make_node("Concat", [note, onset_input], ["onset_inputs"], axis=1))
    onset = stages("onset_2", "onset_inputs")
    outputs = []
    weights.append(numpy_helper.from_array(np.array([0, 1], dtype=np.int64), "output_axes"))
    for value, name, bins in ((contour, "contour", 264), (note, "note", 88), (onset, "onset", 88)):
        nodes.append(helper.make_node("Squeeze", [value, "output_axes"], [name]))
        outputs.append(helper.make_tensor_value_info(name, TensorProto.FLOAT, ["frames", bins]))
    graph = helper.make_graph(
        nodes, "NeuralNote 1.1.0 CNN",
        list(harmonic_stack.graph.input),
        outputs, weights,
    )
    model = helper.make_model(graph, ir_version=frontend.ir_version, opset_imports=frontend.opset_import)
    onnx.checker.check_model(model)

    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as directory:
        staging = Path(directory) / output.name
        with ZipFile(staging, "w", compression=ZIP_DEFLATED) as bundle:
            bundle.writestr("features.onnx", features.SerializeToString())
            bundle.writestr("cnn.onnx", model.SerializeToString())
        # Windows rename rejects an existing destination.
        staging.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="Local Git checkout containing the NeuralNote v1.1.0 tag")
    parser.add_argument("--output", type=Path, default=model_path())
    args = parser.parse_args()
    build(args.upstream, args.output)
    print(args.output)
