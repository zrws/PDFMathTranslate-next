#if DEBUG
using System.Text.Json;
using Microsoft.Web.WebView2.Core;

namespace PDFMathTranslate.Desktop;

internal static class EasyUiVerification
{
    internal static async Task RunAsync(MainWindow window,WorkbenchViewModel vm,string root,JsonElement scenario,Dictionary<string,object> checks)
    {
        if(!await window.ShowEasyUiAsync()) throw new InvalidOperationException(vm.Notice);
        var core=window.EasyUiForTest.View.CoreWebView2;
        checks["render_kind"]="WebView2 CapturePreviewAsync from the live WPF window";
        checks["webview_runtime"]=core.Environment.BrowserVersionString;
        var endpoint=new Uri(scenario.GetProperty("mock_base_url").GetString()!);
        if(!endpoint.IsLoopback) throw new InvalidOperationException("只允许回环测试提供方。");
        if(core.Settings.AreHostObjectsAllowed||core.Settings.IsPasswordAutosaveEnabled||core.Settings.AreDevToolsEnabled)
            throw new InvalidOperationException("WebView2 本地界面策略未生效。");
        var entry=core.Source;
        core.Navigate("about:blank");
        await Task.Delay(250);
        if(core.Source!=entry) throw new InvalidOperationException("本地页面之外的导航未被取消。");
        checks["webview_host_policy"]=true;
        if(scenario.TryGetProperty("preview_saved_task",out var savedTask))
        {
            var taskId=savedTask.GetString();
            await Until(()=>Task.FromResult(vm.Store.Tasks.Any(x=>x.Id==taskId&&x.Status=="done")));
            await VerifyTranslatedPreview(core,vm,vm.Store.Tasks.Single(x=>x.Id==taskId),root,checks);
            return;
        }
        var samples=scenario.GetProperty("samples").EnumerateArray().Select(x=>Path.GetFullPath(x.GetString()!)).ToArray();
        var local=Path.GetFullPath(Path.Combine(Environment.GetEnvironmentVariable("PDF2ZH_APP_ROOT")!,".local"))+Path.DirectorySeparatorChar;
        if(samples.Length!=3 || samples.Any(x=>!x.StartsWith(local,StringComparison.OrdinalIgnoreCase))) throw new InvalidOperationException("示例必须位于测试目录。");
        await Until(()=>Has(core,"h1","翻译工作台"));
        await Capture(core,root,"02-easyui-workbench.png");
        var glass=await core.ExecuteScriptAsync("getComputedStyle(document.querySelector('header[role=banner] > div')).backdropFilter.includes('blur')");
        if(glass!="true") throw new InvalidOperationException("导航玻璃材质未生效。");
        await Click(core,"nav a","设置");
        var previousMotion=vm.Appearance.ReduceMotion;
        vm.Appearance.ReduceMotion=true;
        await Until(async()=>await core.ExecuteScriptAsync("document.querySelector('[data-motion]')?.dataset.motion==='reduced'")=="true");
        await Click(core,"nav a","翻译工作台");
        await Until(()=>Has(core,"h1","翻译工作台"));
        await Capture(core,root,"13-glass-reduced-motion.png");
        vm.Appearance.ReduceMotion=previousMotion;
        checks["glass_navigation_and_reduced_motion"]=true;
        await Click(core,"nav a","模型渠道");
        await Until(()=>Has(core,"h1","模型渠道"));
        await Click(core,"button","新建");
        await Until(()=>Task.FromResult(vm.SelectedChannel==null));
        await Set(core,"API 地址",new Uri(endpoint,"obsolete/v1").AbsoluteUri);
        await Set(core,"API 密钥","owned-abandoned-gateway-key");
        await Set(core,"翻译引擎","DeepSeek");
        await Until(()=>Task.FromResult(vm.BaseUrl=="" && vm.Model==""));
        await Until(async()=>await core.ExecuteScriptAsync("document.querySelector('input[type=password]')?.value === ''")=="true");
        checks["switch_provider_discards_old_endpoint_model_key"]=true;
        await Set(core,"渠道名称","论文翻译渠道");
        await Set(core,"翻译引擎","OpenAICompatible");
        await Set(core,"API 地址",new Uri(endpoint,"a/v1/chat/completions").AbsoluteUri);
        await Set(core,"API 密钥","owned-ui-channel-secret-A");
        await Set(core,"手动输入模型 ID","owned-model-a");
        await Click(core,"button","探测模型");
        await Until(()=>Task.FromResult(vm.DetectedModels.Contains("owned-model-a")));
        await Click(core,"[aria-haspopup=dialog]","owned-model-a");
        await Until(()=>Has(core,"[role=option]","owned-model-a"));
        await Capture(core,root,"03-easyui-model-picker.png");
        await Click(core,"[role=option]","owned-model-a");
        await Click(core,"button","测试渠道");
        await Until(()=>Task.FromResult(vm.ChannelState.Contains("成功",StringComparison.Ordinal)));
        await Set(core,"API 密钥","owned-rejected-fixture");
        await Click(core,"button","测试渠道");
        await Until(()=>Task.FromResult(vm.ChannelState.Contains("401",StringComparison.Ordinal)));
        await Set(core,"API 密钥","owned-ui-channel-secret-A");
        await Click(core,"button","保存并使用");
        await Until(()=>Task.FromResult(vm.ActiveChannelName=="论文翻译渠道"));
        checks["official_model_picker_and_channel_commands"]=true;
        if(!scenario.GetProperty("workflow_layout_only").GetBoolean())
        {
            await VerifyWorkbenchChannelLayout(window,vm,core,root,endpoint);
            checks["saved_channels_switch_with_correct_models_and_fit_workbench"]=true;
            await VerifyPrimaryPages(window,core,root);
            checks["primary_pages_fit_at_both_widths_and_themes"]=true;
        }
        await Set(core,"API 密钥","owned-discarded-draft-on-navigation");
        await Click(core,"nav a","翻译工作台");
        await Click(core,"nav a","模型渠道");
        await Until(async()=>await core.ExecuteScriptAsync("document.querySelector('input[type=password]')?.value === ''")=="true");
        await Click(core,"button","测试渠道");
        await Until(()=>Task.FromResult(vm.ChannelState.Contains("成功",StringComparison.Ordinal)));
        await Set(core,"API 密钥","owned-discarded-draft-on-surface-change");
        window.ShowNativeInterface();
        if(!await window.ShowEasyUiAsync()) throw new InvalidOperationException(vm.Notice);
        await Until(async()=>await core.ExecuteScriptAsync("document.querySelector('input[type=password]')?.value === ''")=="true");
        await Click(core,"nav a","设置");
        var defaultDirectory=Path.Combine(root,"默认译文目录");
        await Set(core,"默认保存目录",defaultDirectory);
        await Click(core,"button","保存目录与方式");
        await Until(()=>Task.FromResult(vm.Notice.StartsWith("保存方式与默认目录已保存",StringComparison.Ordinal)));
        var prefs=await vm.TestApi.JsonAsync("api/prefs");
        if(prefs.GetProperty("download_dir").GetString()!=defaultDirectory || prefs.GetProperty("save_mode").GetString()!="custom")
            throw new InvalidOperationException("默认目录或保存方式没有写入后台。");
        checks["save_directory_button_persists_backend_preferences"]=true;
        await Click(core,"button","保存设置");
        await Until(()=>Task.FromResult(vm.Notice.StartsWith("设置已保存",StringComparison.Ordinal)));
        if(vm.Service!="OpenAICompatible" || vm.Model!="owned-model-a") throw new InvalidOperationException("保存偏好改变了渠道草稿。");
        await Click(core,"nav a","模型渠道");
        await Until(()=>Has(core,"h1","模型渠道"));
        await Click(core,"button","测试渠道");
        await Until(()=>Task.FromResult(vm.ChannelState.Contains("成功",StringComparison.Ordinal)));
        checks["hidden_credential_drafts_discarded"]=true;
        await Click(core,"nav a","翻译工作台");
        await Until(()=>Has(core,"h1","翻译工作台"));
        await Until(()=>Task.FromResult(vm.AssetsReady),60);
        var dom=await DevTools(core,"DOM.getDocument",new{});
        var input=await DevTools(core,"DOM.querySelector",new{nodeId=dom.GetProperty("root").GetProperty("nodeId").GetInt32(),selector="input[type=file]"});
        await DevTools(core,"DOM.setFileInputFiles",new{nodeId=input.GetProperty("nodeId").GetInt32(),files=samples});
        await Until(()=>Task.FromResult(vm.Files.Count==3&&!vm.ImportBusy),90);
        checks["official_file_input_imports_three_real_pdfs"]=vm.Files.All(x=>Path.IsPathFullyQualified(x.SourceDirectory));
        if(!(bool)checks["official_file_input_imports_three_real_pdfs"]) throw new InvalidOperationException("PDF 原路径丢失。");
        await VerifyLongPdf(window,vm,core,root,samples,checks);
        await Click(core,"button[aria-label]","预览 "+Path.GetFileName(samples[1]));
        await Until(()=>Has(core,"section[aria-label='文档预览'] h2",Path.GetFileName(samples[1])));
        await Click(core,"button[aria-label]","预览 "+Path.GetFileName(samples[0]));
        await Until(()=>Has(core,"section[aria-label='文档预览'] h2",Path.GetFileName(samples[0])));
        await Click(core,"button[aria-label]","适合宽度");
        await Click(core,"button[aria-label]","适合整页");
        checks["batch_selection_and_preview_zoom"]=true;
        await Set(core,"目标语言","zh-CN");
        await Click(core,"button[aria-expanded]","页码与输出");
        await Click(core,"[role=switch]","仅译文");
        await Until(()=>Task.FromResult(!vm.Mono&&vm.Dual));
        if(!scenario.GetProperty("workflow_layout_only").GetBoolean())
        {
            await Click(core,"[role=switch]","仅译文");
            await Until(()=>Task.FromResult(vm.Mono&&vm.Dual));
        }
        await Click(core,"button[aria-expanded]","页码与输出");
        await Click(core,"button[aria-expanded]","保存位置");
        await Click(core,"[role=switch]","直接保存到源 PDF 旁边");
        await Until(()=>Task.FromResult(vm.UseSourceDirectory));
        await Click(core,"button[aria-expanded]","保存位置");
        await Until(async()=>await core.ExecuteScriptAsync("document.querySelector('img[alt^=PDF]')?.complete === true")=="true");
        window.Width=980;window.Height=720;
        await CheckLayout(core);
        await Capture(core,root,"04-easyui-batch-980.png");
        window.Width=1380;window.Height=920;
        await CheckLayout(core);
        await Capture(core,root,"05-easyui-batch.png");
        checks["batch_layout_fits_both_widths"]=true;
        if(scenario.GetProperty("workflow_layout_only").GetBoolean()) return;
        await Click(core,"button","翻译全部 3 份");
        await Until(()=>Task.FromResult(vm.Store.Tasks.Count==3&&vm.Files.Count==0),75);
        await Click(core,"nav a","任务队列");
        await Until(()=>Has(core,"h1","任务队列"));
        await Capture(core,root,"06-easyui-task-table.png");
        var removed=vm.Store.Tasks.Single(x=>x.Filename==Path.GetFileName(samples[2]));
        var other=vm.Store.Tasks.Single(x=>x.Filename==Path.GetFileName(samples[1]));
        vm.SelectedTask=other;
        await ExpandTask(core,removed.Filename);
        var row=$"[data-task-id='{removed.Id}'] button";
        await Click(core,row,"取消任务");
        await Until(()=>Task.FromResult(removed.Status=="cancelled"));
        vm.SelectedTask=other;
        await Click(core,row,"按原配置重试");
        await Until(()=>Task.FromResult(vm.Store.Tasks.Count==4));
        if(other.Status=="cancelled"||vm.Store.Tasks.Count(x=>x.Filename==removed.Filename)!=2)
            throw new InvalidOperationException("取消或重试影响了其他任务。");
        checks["task_actions_use_row_identity"]=true;
        await Until(()=>Task.FromResult(vm.Store.Tasks.All(t=>t.Terminal)),900);
        if(vm.Store.Tasks.Where(t=>t.Id!=removed.Id).Any(t=>t.Status!="done"||!t.Kinds.ToHashSet().SetEquals(["dual","mono"])))
            throw new InvalidOperationException(string.Join("；",vm.Store.Tasks.Select(t=>$"{t.Filename}: {t.StatusLabel} {t.Error}")));
        var task=vm.Store.Tasks.Single(x=>x.Filename==Path.GetFileName(samples[0]));
        await VerifyTranslatedPreview(core,vm,task,root,checks);
        await vm.ImportAsync([samples[1]]);
        await Until(()=>Has(core,"section[aria-label='文档预览'] h2",Path.GetFileName(samples[1])));
        await VerifySource(core,vm);
        await OpenTaskPreview(core,task.Filename,task.Id);
        await Until(()=>Task.FromResult(vm.SelectedFile==null && vm.SelectedTask?.Id==task.Id));
        await VerifySource(core,vm);
        await Click(core,"[role=switch][aria-label='译文']","");
        await Until(async()=>await core.ExecuteScriptAsync("document.querySelector('[role=switch][aria-label=译文]')?.getAttribute('aria-checked')==='true'")=="true");
        await Click(core,"button[aria-label]","预览 "+Path.GetFileName(samples[1]));
        await Until(()=>Task.FromResult(vm.SelectedFile?.Filename==Path.GetFileName(samples[1])));
        await VerifySource(core,vm);
        await OpenTaskPreview(core,task.Filename,task.Id);
        await Click(core,"[role=switch][aria-label='译文']","");
        vm.SelectedTask=removed;
        await Until(()=>Has(core,"section[aria-label='文档预览'] h2",removed.Filename));
        await VerifySource(core,vm);
        checks["source_png_matches_after_pending_and_historical_selection"]=true;
        await Click(core,"nav a","文档输出");
        await Until(()=>Has(core,"h1","文档输出"));
        await Click(core,"[data-component=ExpandableDataRow] button[aria-expanded]","论文1");
        await Click(core,"button","查看版本");
        await Click(core,"[role=switch]","仅译文");
        await Until(()=>Task.FromResult(vm.ExportToSource && vm.SelectedExportKinds.SequenceEqual(["dual"])));
        await Click(core,"button","保存选中结果");
        await Until(()=>Task.FromResult(task.SavedFiles.Count==1));
        var sourceFolder=Path.GetDirectoryName(samples[0])!;
        if(Path.GetDirectoryName(task.SavedFiles[0].FullPath)!=sourceFolder ||
           !task.SavedFiles[0].Filename.EndsWith("_双语对照.pdf") ||
           !File.Exists(task.SavedFiles[0].FullPath) ||
           Directory.GetFiles(sourceFolder,"*.pdf").Length!=2)
            throw new InvalidOperationException("源目录必须只有原文和本次选中的双语对照。");

        await Click(core,"button","使用默认目录");
        await Until(()=>Task.FromResult(!vm.ExportToSource&&vm.ExportDirectory==defaultDirectory));
        await Click(core,"[role=switch]","仅译文");
        await Until(()=>Task.FromResult(vm.ExportMono));
        await Click(core,"[role=switch]","双语对照");
        await Until(()=>Task.FromResult(vm.SelectedExportKinds.SequenceEqual(["mono"])));
        await Click(core,"button","保存选中结果");
        await Until(()=>Task.FromResult(task.SavedFiles.Count==2));
        if(Directory.GetFiles(defaultDirectory,"*.pdf",SearchOption.AllDirectories) is not [var mono]
           || !mono.EndsWith("_译文.pdf") || !task.SavedFiles.Any(x=>x.FullPath==mono))
            throw new InvalidOperationException("默认目录必须只生成本次勾选的仅译文。");
        checks["source_and_default_buttons_save_only_the_selected_pdf"]=true;

        var customDirectory=Path.Combine(root,"自定义目录");
        await Set(core,"保存目录",customDirectory);
        await Click(core,"button","保存选中结果");
        await Until(()=>Task.FromResult(task.SavedFiles.Count==3));
        await Click(core,"button","保存选中结果");
        await Until(()=>Task.FromResult(task.SavedFiles.Count==4));
        var versions=Directory.GetFiles(customDirectory,"*.pdf",SearchOption.AllDirectories);
        if(versions.Length!=2 || !versions.Any(x=>x.EndsWith("_译文.pdf")) ||
           !versions.Any(x=>x.EndsWith("_译文_第2版.pdf")) ||
           versions.Any(path=>!task.SavedFiles.Any(file=>file.FullPath==path)))
            throw new InvalidOperationException("自定义目录未保留两份仅译文及其版本。");
        checks["typed_custom_directory_saves_two_real_versions"]=true;
        await Capture(core,root,"07-easyui-article-output.png");
        await Click(core,"[aria-label=切换深色]","");
        await Until(async()=>await core.ExecuteScriptAsync("document.documentElement.classList.contains('dark')")=="true");
        await Capture(core,root,"08-easyui-output-dark.png");
        checks["three_real_translations_seven_pages_and_export_versions"]=true;
        await Click(core,"nav a","调用记录");
        await Until(()=>Has(core,"tr","文档翻译"));
        await Click(core,"[aria-label=切换浅色]","");
        await Until(async()=>await core.ExecuteScriptAsync("!document.documentElement.classList.contains('dark')")=="true");
        await Capture(core,root,"10-model-calls.png");
        await Click(core,"[role=switch]","只看失败");
        await Until(()=>Has(core,"tr","失败"));
        await Click(core,"tr button[aria-expanded=false]","");
        await Until(()=>Has(core,"main","HTTP 401"));
        await Capture(core,root,"11-model-calls-failure.png");
        await Click(core,"nav a","任务队列");
        await ExpandTask(core,task.Filename);
        await Click(core,$"[data-task-id='{task.Id}'] button","查看调用记录");
        await Until(()=>Has(core,"h2",task.Filename));
        await Until(()=>Has(core,"tr","文档翻译"));
        var history=await vm.ReadCallsAsync(task.Id,0,false);
        var entries=history.GetProperty("rows").EnumerateArray().ToArray();
        if(entries.Length==0 || entries.Any(x=>x.GetProperty("filename").GetString()!=task.Filename ||
            x.GetProperty("model").GetString()!="owned-model-a" || x.GetProperty("input_tokens").GetInt32()!=12 ||
            x.GetProperty("output_tokens").GetInt32()!=16)) throw new InvalidOperationException("调用与实际用量不符。");
        await Click(core,"tr button[aria-expanded=false]","");
        await Until(()=>Has(core,"main","输入 Token 12"));
        await Capture(core,root,"12-article-model-calls.png");
        checks["third_party_gateway_scoped_usage_failure_filter"]=true;
        var result=await vm.TestApi.JsonAsync("api/tasks");
        File.WriteAllText(Path.Combine(root,"actual-tasks.json"),result.GetRawText());
    }

    private static async Task VerifyLongPdf(MainWindow window,WorkbenchViewModel vm,CoreWebView2 core,
        string root,string[] samples,Dictionary<string,object> checks)
    {
        const string preview="section[aria-label='文档预览']";
        var filename=Path.GetFileName(samples[2]);
        var longFile=vm.Files.Single(f=>f.Filename==filename);
        await Click(core,"button[aria-label]","预览 "+Path.GetFileName(samples[1]));
        await Until(()=>Task.FromResult(vm.SelectedFile?.Id!=longFile.Id));
        await Click(core,"button[aria-label]","预览 "+filename);
        await Until(()=>Task.FromResult(vm.SelectedFile?.Id==longFile.Id));
        await VerifySource(core,vm);
        await Until(async()=>await core.ExecuteScriptAsync("document.querySelector('img[alt=\"PDF 第 1 页\"]')?.naturalWidth > 0")=="true");
        foreach(var width in new[]{980,1380})
        {
            window.Width=width;
            window.Height=920;
            await CheckLayout(core);
            var issues=await core.ExecuteScriptAsync("""
                (() => {
                    const preview=document.querySelector('section[aria-label="文档预览"]');
                    const upload=document.querySelector('section[aria-label="文件导入"]');
                    const sidebar=preview.parentElement.nextElementSibling.getBoundingClientRect();
                    const outside = [...preview.children, upload.firstElementChild].some(node => {
                        const box = node.getBoundingClientRect();
                        return box.bottom>sidebar.top && box.top<sidebar.bottom && box.right>sidebar.left+1;
                    });
                    const title=preview.querySelector('h2');
                    const heading=title.parentElement.getBoundingClientRect();
                    const action=preview.querySelector('button[aria-label="适合宽度"]').getBoundingClientRect();
                    return outside || action.right>heading.right+1 || title.getBoundingClientRect().right>action.left ||
                        title.title!==title.textContent || title.scrollWidth<=title.clientWidth ||
                        getComputedStyle(title).textOverflow!=='ellipsis';
                })()
                """);
            if(issues!="false") throw new InvalidOperationException($"长文件名越过工作台列宽（{width}）。");
            await Capture(core,root,$"16-long-filename-{width}.png");
        }
        checks["long_filename_selects_and_renders_inside_workbench"]=true;

        // The upload belongs to the isolated test profile, never a user's source PDF.
        var uploaded=Path.Combine(vm.DataDirectory,"work","uploads",longFile.Id);
        var held=uploaded+".held";
        await Click(core,"button[aria-label]","预览 "+Path.GetFileName(samples[1]));
        await Until(()=>Task.FromResult(vm.SelectedFile?.Id!=longFile.Id));
        File.Move(uploaded,held);
        try
        {
            await Click(core,"button[aria-label]","预览 "+filename);
            await Until(()=>Has(core,preview,"暂时无法预览这一页。"));
            var controls=await core.ExecuteScriptAsync("document.querySelector('section[aria-label=文档预览] form')===null");
            if(controls!="true") throw new InvalidOperationException("预览失败时显示了页码控件。");
            await Capture(core,root,"17-preview-retry.png");
        }
        finally { File.Move(held,uploaded); }
        await Click(core,preview+" button","重试预览");
        await VerifySource(core,vm);
        checks["preview_retry_recovers_without_invalid_page_count"]=true;

        await Click(core,"button[aria-label]","移除 "+filename);
        await Until(()=>Task.FromResult(vm.Files.Count==2 && vm.Files.All(f=>f.Id!=longFile.Id)));
        await vm.ImportAsync([samples[2]]);
        await Until(()=>Task.FromResult(vm.Files.Count==3 && vm.SelectedFile?.Filename==filename));
        checks["long_filename_can_be_removed_and_reimported"]=true;
    }

    private static async Task VerifyTranslatedPreview(CoreWebView2 core,WorkbenchViewModel vm,TaskRow task,string root,Dictionary<string,object> checks)
    {
        const string previewSwitch="[role=switch][aria-label='译文']";
        vm.SelectedTask=task;
        await Click(core,"nav a","翻译工作台");
        await Click(core,previewSwitch,"");
        await Until(async()=>await core.ExecuteScriptAsync("document.querySelector('[role=switch][aria-label=译文]')?.getAttribute('aria-checked') === 'true' && document.querySelector('img[alt=\"PDF 第 1 页\"]')?.complete === true")=="true");
        await Set(core,"预览页码","7");
        await Click(core,"button","跳转");
        await Until(async()=>await core.ExecuteScriptAsync("document.querySelector('img[alt=\"PDF 第 7 页\"]')?.complete === true")=="true");
        var expected=await vm.PreviewAsync(7,true,CancellationToken.None);
        var shown=await core.ExecuteScriptAsync("document.querySelector('img[alt=\"PDF 第 7 页\"]')?.getAttribute('src')");
        if(expected is not {Page:7,Pages:>=7}||JsonSerializer.Deserialize<string>(shown)!="data:image/png;base64,"+Convert.ToBase64String(expected.Image))
            throw new InvalidOperationException("显示的第七页与实际译文预览不一致。");
        checks["translated_preview_page_seven_matches_backend"]=true;
        checks["preview_task_id"]=task.Id;
        await Capture(core,root,"09-easyui-page-seven-translated.png");
    }

    private static async Task OpenTaskPreview(CoreWebView2 core,string filename,string id)
    {
        await Click(core,"nav a","任务队列");
        await ExpandTask(core,filename);
        await Click(core,$"[data-task-id='{id}'] button","预览文档");
        await Until(()=>Has(core,"h1","翻译工作台"));
    }

    private static async Task VerifySource(CoreWebView2 core,WorkbenchViewModel vm)
    {
        var expected=await vm.PreviewAsync(1,false,CancellationToken.None)
            ?? throw new InvalidOperationException("无法读取源 PDF。");
        var uri="data:image/png;base64,"+Convert.ToBase64String(expected.Image);
        await Until(async()=>JsonSerializer.Deserialize<string>(await core.ExecuteScriptAsync(
            "document.querySelector('img[alt=\"PDF 第 1 页\"]')?.getAttribute('src') ?? null"))==uri);
    }

    private static async Task ExpandTask(CoreWebView2 core,string filename)
    {
        var name=JsonSerializer.Serialize(filename);
        await Until(async()=>await core.ExecuteScriptAsync($"(()=>{{const label=[...document.querySelectorAll('tr [title]')].find(x=>x.title==={name});const toggle=label?.closest('tr')?.querySelector('button[aria-expanded=false]');if(!toggle)return false;toggle.click();return true;}})()") == "true");
    }

    private static async Task<JsonElement> DevTools(CoreWebView2 core,string method,object input)
    {
        var value=await core.CallDevToolsProtocolMethodAsync(method,JsonSerializer.Serialize(input));
        using var document=JsonDocument.Parse(value);
        return document.RootElement.Clone();
    }

    private static async Task<bool> Has(CoreWebView2 core,string selector,string text)
        =>await core.ExecuteScriptAsync($"Array.from(document.querySelectorAll({JsonSerializer.Serialize(selector)})).some(x=>x.textContent.includes({JsonSerializer.Serialize(text)}))")=="true";

    private static async Task Set(CoreWebView2 core,string label,string value)
    {
        var selector=JsonSerializer.Serialize($"[aria-label='{label}']");
        var raw=await core.ExecuteScriptAsync($"(()=>{{const el=document.querySelector({selector});if(!el)return false;const p=el instanceof HTMLSelectElement?HTMLSelectElement.prototype:HTMLInputElement.prototype;Object.getOwnPropertyDescriptor(p,'value').set.call(el,{JsonSerializer.Serialize(value)});el.dispatchEvent(new Event('input',{{bubbles:true}}));el.dispatchEvent(new Event('change',{{bubbles:true}}));return true;}})()");
        if(raw!="true") throw new InvalidOperationException("找不到字段："+label);
        await Task.Delay(180);
    }

    private static async Task Click(CoreWebView2 core,string selector,string text)
    {
        try
        {
            await Until(async()=>await core.ExecuteScriptAsync($"(()=>{{const e=Array.from(document.querySelectorAll({JsonSerializer.Serialize(selector)})).find(x=>!x.disabled&&x.getClientRects().length>0&&(x.textContent.includes({JsonSerializer.Serialize(text)})||(x.getAttribute('aria-label')||'').includes({JsonSerializer.Serialize(text)})));if(!e)return false;e.click();return true;}})()")=="true");
        }
        catch(TimeoutException exception) {throw new InvalidOperationException("无法操作 EasyUI 控件："+text+" ("+selector+")",exception);}
    }

    private static async Task Until(Func<Task<bool>> predicate,int seconds=20)
    {
        var deadline=DateTime.UtcNow.AddSeconds(seconds);
        while(!await predicate())
        {
            if(DateTime.UtcNow>=deadline) throw new TimeoutException("等待 EasyUI 交互超时。");
            await Task.Delay(120);
        }
    }

    private static async Task VerifyWorkbenchChannelLayout(
        MainWindow window,WorkbenchViewModel vm,CoreWebView2 core,string root,Uri endpoint)
    {
        const string primaryName="论文翻译渠道";
        const string primaryModel="owned-model-a";
        string longName=string.Concat(Enumerable.Repeat("超长渠道名称",12));
        string longModel="gateway/"+new string('M',220);
        await Click(core,"button","新建");
        await Until(()=>Task.FromResult(vm.SelectedChannel==null));
        await Set(core,"渠道名称",longName);
        await Set(core,"API 地址",new Uri(endpoint,"b/v1/chat/completions").AbsoluteUri);
        await Set(core,"API 密钥","owned-ui-channel-secret-B");
        await Set(core,"手动输入模型 ID",longModel);
        await Click(core,"button","保存并使用");
        await Until(()=>Task.FromResult(vm.ChannelState.Contains("已保存并使用") &&
            vm.ActiveChannelName==longName && vm.ActiveModel==longModel));
        await Click(core,"button","测试渠道");
        await Until(()=>Task.FromResult(vm.ChannelState.Contains("成功")));
        await ChooseSavedChannel(vm,core,primaryName,primaryModel);
        await ChooseSavedChannel(vm,core,longName,longModel);
        await Click(core,"nav a[href='#workbench']","翻译工作台");
        await Until(()=>Has(core,"h1","翻译工作台"));
        await Until(()=>Has(core,"main aside",longModel));
        window.Width=980;
        window.Height=720;
        await Task.Delay(500);
        await Capture(core,root,"14-workbench-after-long-channel.png");
        var result=await core.ExecuteScriptAsync("""
            (() => {
              const aside=document.querySelector('main aside');
              const action=[...aside.querySelectorAll('button')].find(x=>x.textContent.trim()==='渠道管理');
              const label=[...aside.querySelectorAll('p[title]')].find(x=>x.title.startsWith('gateway/'));
              const heading=document.querySelector('main h1');
              const navigation=document.querySelector('header[role=banner]');
              if(!action || !label || !heading || !navigation)return 'missing controls';
              const button=action.getBoundingClientRect(), model=label.getBoundingClientRect();
              const card=aside.getBoundingClientRect();
              const issues=[];
              if(model.right>button.left+1 && model.top<button.bottom && button.top<model.bottom)
                issues.push('text and action overlap');
              if(button.right>card.right || button.left<card.left || model.left<card.left)
                issues.push('channel row overflows its card');
              if(aside.scrollWidth>aside.clientWidth+2)issues.push('aside overflows');
              if(heading.getBoundingClientRect().top<navigation.getBoundingClientRect().bottom)
                issues.push('navigation covers heading');
              if(document.querySelector('main').scrollWidth>document.querySelector('main').clientWidth+2)
                issues.push('page overflows');
              return issues;
            })()
            """);
        if(result!="[]") throw new InvalidOperationException("选择长渠道后工作台内容重叠："+result);
        window.Width=1380;
        window.Height=920;
        await Click(core,"button","渠道管理");
        await Until(()=>Has(core,"h1","模型渠道"));
        await ChooseSavedChannel(vm,core,primaryName,primaryModel);
    }

    private static async Task ChooseSavedChannel(
        WorkbenchViewModel vm,CoreWebView2 core,string name,string model)
    {
        await Click(core,"main aside button[aria-pressed]",name);
        await Until(()=>Task.FromResult(vm.SelectedChannel?.Name==name));
        await Click(core,"button","使用所选渠道");
        await Until(()=>Task.FromResult(vm.ChannelState.Contains("已切换到") &&
            vm.ActiveChannelName==name && vm.ActiveModel==model));
    }

    private static async Task VerifyPrimaryPages(MainWindow window,CoreWebView2 core,string root)
    {
        var pages=new (string Route,string Name)[]
        {
            ("workbench","翻译工作台"),("results","文档输出"),("glossary","术语表"),
            ("tasks","任务队列"),("channels","模型渠道"),("calls","调用记录"),("settings","设置")
        };
        window.Width=980;
        window.Height=720;
        await CheckPages("14-ui-light-cards.png");
        await Click(core,"[aria-label=切换深色]","");
        await Until(async()=>await core.ExecuteScriptAsync("document.documentElement.classList.contains('dark')")=="true");
        window.Width=1380;
        window.Height=920;
        await CheckPages("15-ui-dark-cards.png");
        await Click(core,"[aria-label=切换浅色]","");
        await Until(async()=>await core.ExecuteScriptAsync("!document.documentElement.classList.contains('dark')")=="true");
        await Click(core,"nav a[href='#channels']","模型渠道");
        await Until(()=>Has(core,"h1","模型渠道"));

        async Task CheckPages(string screenshot)
        {
            foreach(var (route,name) in pages)
            {
                await Click(core,$"nav a[href='#{route}']",name);
                await Until(()=>Has(core,"h1",name));
                await Task.Delay(280);
                var result=await core.ExecuteScriptAsync("""
                    (() => {
                      const main=document.querySelector('main');
                      const nav=document.querySelector('nav');
                      const heading=main.querySelector('h1');
                      const issues=[];
                      if(main.scrollWidth>main.clientWidth+2)issues.push('horizontal content overflow');
                      if(nav.scrollWidth>nav.clientWidth+2)issues.push('navigation overflow');
                      if(heading.getBoundingClientRect().top<document.querySelector('header[role=banner]').getBoundingClientRect().bottom)
                        issues.push('heading behind navigation');
                      const cards=[...main.querySelectorAll('section')].filter(e=>e.querySelector('h2'));
                      if(heading.textContent==='设置' && cards.filter(e=>parseFloat(getComputedStyle(e).borderTopLeftRadius)>=16).length<3)
                        issues.push('settings cards missing');
                      return issues;
                    })()
                    """);
                if(result!="[]") throw new InvalidOperationException($"{name} 页面布局检查失败：{result}");
            }
            await Capture(core,root,screenshot);
        }
    }

    private static async Task CheckLayout(CoreWebView2 core)
    {
        await Task.Delay(450);
        var overflow=await core.ExecuteScriptAsync("['html','main','main aside','main aside ul','section[aria-label=文档预览]'].flatMap(s=>{const e=document.querySelector(s);return !e || e.scrollWidth>e.clientWidth+2 ? [[s,e?.scrollWidth,e?.clientWidth]] : []})");
        var fits=await core.ExecuteScriptAsync("(()=>{const nav=document.querySelector('nav'), links=[...nav.querySelectorAll('a')].filter(x=>x.getClientRects().length);const box=nav.getBoundingClientRect();return links.every(x=>{const r=x.getBoundingClientRect();return r.left>=box.left-2 && r.right<=box.right+2;}) && nav.scrollWidth<=nav.clientWidth+2;})()");
        if(fits!="true") throw new InvalidOperationException("玻璃导航超出工作区。");
        if(overflow!="[]") throw new InvalidOperationException("窗口内出现横向溢出 "+overflow);
    }

    private static async Task Capture(CoreWebView2 core,string root,string filename)
    {
        await Task.Delay(550);
        using var stream=File.Create(Path.Combine(root,filename));
        await core.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png,stream);
    }
}
#endif
