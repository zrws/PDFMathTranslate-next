"""Versioned streaming export and content-bound, durable receipts."""
import copy
import datetime
import os
import re
import shutil
import threading
import uuid
from pathlib import Path

from .native_engine import transfer
from .storage import file_identity, fingerprint


def directory(value):
    path = Path(value)
    if not path.is_absolute() or str(path).startswith(("\\\\.\\", "\\\\?\\")):
        raise ValueError("请选择有效的绝对保存目录。")
    return path.resolve()


def safe_stem(filename):
    stem = re.sub(r'[<>:"/\\|?*\x00-\x1f]', "_", Path(filename).stem).strip(" .")[:100] or "文档"
    if stem.upper() in {"CON", "PRN", "AUX", "NUL", *("COM"+str(i) for i in range(1, 10)), *("LPT"+str(i) for i in range(1, 10))}: stem = "_"+stem
    return stem


class Exports:
    def __init__(self, store):
        self.store = store
        self.lock = threading.RLock()

    @staticmethod
    def retained_task(task):
        value=copy.deepcopy(task)
        value.pop("file_path",None);value.pop("cancel_requested",None)
        value["options"]={k:v for k,v in task.get('options',{}).items() if k in {'export_dir','save_mode','source_directory','no_dual','no_mono','auto_term_extraction'}}
        return value

    def durable(self, mutate):
        with self.store.lock:
            before=copy.deepcopy(self.store.state)
            try:mutate(self.store.state);self.store._persist()
            except Exception:self.store.state=before;raise

    def receipt(self, payload, *, automatic=False):
        with self.lock:
            task = self.store.retained(payload["task_id"])
            if not task or not (task["status"] == "done" or automatic and task.get("saving")):
                raise ValueError("任务尚无可保存的产物。")
            output = task["outputs"].get(payload["kind"])
            if not output or payload["output_revision"] != output["output_revision"] or any(payload[k] != output[k] for k in ("size_bytes", "sha256")):
                raise ValueError("保存回执与产物内容或修订不一致，暂存产物已保留。")
            immutable = {k: payload[k] for k in ("task_id", "kind", "output_revision", "saved_path", "size_bytes", "sha256")}
            old = self.store.state["receipts"].get(payload["export_id"])
            if old:
                if old["identity"] != immutable: raise ValueError("同一保存标识不能换目标路径、修订或内容。")
            saved = directory(payload["saved_path"])
            status = "pending_verification"
            try:
                actual = file_identity(saved)
                if actual == {k: output[k] for k in ("size_bytes", "sha256")}: status = "verified"
            except OSError:
                pass
            record = {"export_id": payload["export_id"], "identity": immutable, "status": status, "saved_at": old.get("saved_at") if old else payload.get("saved_at"),"task":self.retained_task(task)}
            self.durable(lambda state:state["receipts"].__setitem__(payload["export_id"],record))
            if status=="verified" and str(saved) not in task.get("saved_paths",[]):
                current=self.store.retained(task["id"])
                self.store.saved(task["id"],current.get("saved_paths",[])+[str(saved)])
            # Policy: retain staging. No path-existence-based destructive cleanup.
            return copy.deepcopy({k:v for k,v in record.items() if k!="task"})

    def save(self, task_id, destination, export_id, *, alongside=False, kinds=None, automatic=False):
        uuid.UUID(export_id)
        target = directory(destination)
        with self.lock:
            task = self.store.retained(task_id)
            if not task or not (task["status"] == "done" or automatic and task.get("saving")) or not task["outputs"]:
                raise ValueError("请选择已完成且有输出的任务。")
            options=task.get('options',{})
            outputs={kind:out for kind,out in task['outputs'].items() if kind in {'dual','mono','glossary'} and not (kind=='dual' and options.get('no_dual')) and not (kind=='mono' and options.get('no_mono'))}
            if kinds is not None:
                if not isinstance(kinds,list) or not kinds or len(kinds)>3 or any(not isinstance(k,str) or k not in outputs for k in kinds):raise ValueError('请至少选择一种已生成的输出。')
                outputs={kind:out for kind,out in outputs.items() if kind in kinds}
            if not outputs:raise ValueError('所选输出没有生成，请检查任务的输出选项。')
            identity={"task_id": task_id, "directory": str(target), "outputs": {kind:{k:out[k] for k in ("output_revision","size_bytes","sha256")} for kind,out in outputs.items()}}
            if alongside:identity['layout']='source'
            if kinds is not None:identity['selected_kinds']=sorted(set(kinds))
            request_hash = fingerprint(identity)
            existing = self.store.state["exports"].get(export_id)
            if existing and existing["fingerprint"] != request_hash: raise ValueError("同一保存请求不能修改内容或目录。")
            if not existing:
                self.durable(lambda state:state["exports"].__setitem__(export_id,{"fingerprint":request_hash,"files":{},"task":self.retained_task(task)}))
            with self.store.lock:operation = copy.deepcopy(self.store.state["exports"][export_id])
            stem = safe_stem(task["filename"])
            folder = target if alongside else target/stem
            if existing and operation['files']:folder=Path(next(iter(operation['files'].values()))).parent
            folder.mkdir(parents=True, exist_ok=True)
            required = sum(o["size_bytes"] for o in outputs.values())
            if shutil.disk_usage(folder).free < required+8*1024*1024: raise ValueError("保存目录磁盘空间不足，请更换目录。暂存产物已保留。")
            for kind, output in outputs.items():
                if kind not in {"dual", "mono", "glossary"}: continue
                saved = operation["files"].get(kind)
                if saved:
                    path = Path(saved)
                    if path.exists():
                        if file_identity(path) != {k: output[k] for k in ("size_bytes", "sha256")}: raise ValueError("上次保存的文件已改变，请发起一次新的保存。暂存仍保留。")
                    else:
                        self._copy(Path(output["path"]), path, output)
                else:
                    suffix = ".csv" if kind == "glossary" else ".pdf"
                    label = {"dual": "双语对照", "mono": "译文", "glossary": "术语表"}[kind]
                    version = 1
                    while True:
                        path = folder/(stem+"_"+label+("" if version == 1 else f"_第{version}版")+suffix)
                        reservation = path.with_name(path.name+".reserve")
                        try:
                            with reservation.open("x", encoding="ascii") as stream: stream.write(export_id)
                        except FileExistsError:
                            version += 1
                            continue
                        if path.exists():
                            reservation.unlink()
                            version += 1
                            continue
                        break
                    try:
                        operation["files"][kind] = str(path)
                        self.durable(lambda state:state["exports"].__setitem__(export_id,copy.deepcopy(operation))) # intent before copy
                        self._copy(Path(output["path"]), path, output)
                    finally:
                        reservation.unlink(missing_ok=True)
                receipt_id = str(uuid.uuid5(uuid.UUID(export_id), kind))
                record = self.receipt({"export_id": receipt_id, "task_id": task_id, "kind": kind, "output_revision": output["output_revision"], "saved_path": str(path), "size_bytes": output["size_bytes"], "sha256": output["sha256"]}, automatic=automatic)
                if record["status"] != "verified":
                    raise ValueError("无法确认已保存的文件，请检查保存目录。暂存产物已保留。")
            paths = list(dict.fromkeys(self.store.retained(task_id).get("saved_paths", [])+list(operation["files"].values())))
            return self.store.saved(task_id,paths)

    @staticmethod
    def _copy(source, target, identity):
        if target.exists(): raise ValueError("目标文件已存在，请重新选择版本。")
        partial = target.with_name("."+uuid.uuid4().hex+".partial")
        expected = {k: identity[k] for k in ("size_bytes", "sha256")}
        created = False
        try:
            with source.open("rb", buffering=0) as src, partial.open("xb", buffering=0) as dest:
                created = True
                copied = transfer(src, dest)
                if copied is None:
                    while chunk := src.read(1024 * 1024):
                        remaining = memoryview(chunk)
                        while remaining:
                            count = dest.write(remaining)
                            if not count:
                                raise OSError("写入保存文件失败。")
                            remaining = remaining[count:]
                    os.fsync(dest.fileno())
                elif copied != expected:
                    raise ValueError("文件校验失败，未提交保存。")
            if file_identity(partial) != expected:
                raise ValueError("文件校验失败，未提交保存。")
            # Publish only the verified file. Neither operation replaces an existing target.
            if os.name == "nt":
                os.rename(partial, target)
            else:
                os.link(partial, target)
        finally:
            if created:
                partial.unlink(missing_ok=True)
