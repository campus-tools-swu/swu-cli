$bin = (Get-Command swu.exe -ErrorAction Stop).Source
$action = New-ScheduledTaskAction -Execute $bin -Argument 'checkin status'
Register-ScheduledTask -TaskName SwuDailyStatus -Action $action -Trigger (New-ScheduledTaskTrigger -Daily -At 9pm)
