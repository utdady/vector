<#
.SYNOPSIS  Generate a large Vector template (version 2) for scale tests, then import it in Data -> Import.
.EXAMPLE   .\gen_template.ps1 -Goals 50 -TasksPerGoal 200 -Out .\bench-10k.json
#>
param([int]$Goals = 50, [int]$TasksPerGoal = 200, [string]$Out = ".\bench-template.json")
$cats = "Career", "Education", "Fitness", "Personal", "Finance", "Social"
$prio = "high", "medium", "low"
$start = Get-Date
$goalList = for ($g = 1; $g -le $Goals; $g++) {
  $tasks = for ($t = 1; $t -le $TasksPerGoal; $t++) {
    @{ title = "Bench g$g task $t"; due_date = $start.AddDays($t % 90).ToString("yyyy-MM-dd"); priority = $prio[$t % 3] }
  }
  @{
    title = "Bench goal $g"; category = $cats[$g % $cats.Count]; plan_days = 90
    milestones = @(@{ day = 30; title = "Milestone 30" })
    metrics = @(@{ name = "Metric $g"; unit = "u"; baseline = 0; target = 100; direction = "up" })
    habits = @(@{ name = "Habit $g"; target_per_week = 5 })
    tasks = @($tasks)
  }
}
$json = @{ version = 2; goals = @($goalList) } | ConvertTo-Json -Depth 8 -Compress
$Out = [System.IO.Path]::GetFullPath($Out)
[System.IO.File]::WriteAllText($Out, $json, (New-Object System.Text.UTF8Encoding($false)))  # no BOM
Write-Host "Wrote $Out ($($Goals * $TasksPerGoal) tasks)"
