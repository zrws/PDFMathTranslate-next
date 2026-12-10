namespace PDFMathTranslate.Desktop;

// Presentation of the existing backend phase; never estimate a phase from a percentage.
public sealed record TaskStep(string Label,string State)
{
    public static IReadOnlyList<TaskStep> For(string status,string phase)
    {
        var current=status=="done"?3:status=="queued"?-1:phase switch {"running"=>1,"finalizing"=>2,_=>0};
        return new[]{"1 准备","2 翻译与排版","3 整理","4 完成"}.Select((label,index)=>
            new TaskStep(label,index<current||status=="done"?"done":index==current?status:"queued")).ToArray();
    }
}
