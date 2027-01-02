package dev.pts.toolchainsmoke

import android.os.Bundle
import android.content.Context
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.room.Dao
import androidx.room.Database
import androidx.room.Entity
import androidx.room.Insert
import androidx.room.PrimaryKey
import androidx.room.Query
import androidx.room.RoomDatabase
import androidx.work.Worker
import androidx.work.WorkerParameters

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent { MaterialTheme { Text("PTS Android toolchain: native result ${NativeProbe.value()}") } }
    }
}

object NativeProbe {
    init { System.loadLibrary("toolchain_probe") }
    external fun value(): Int
    external fun encodeMp3(pcm: ShortArray, sampleRate: Int): ByteArray
}

@Entity
data class ProbeRow(@PrimaryKey val id: Int, val text: String)

@Dao
interface ProbeDao {
    @Insert fun insert(row: ProbeRow)
    @Query("SELECT text FROM ProbeRow WHERE id = :id") fun text(id: Int): String?
}

@Database(entities = [ProbeRow::class], version = 1, exportSchema = false)
abstract class ProbeDatabase : RoomDatabase() {
    abstract fun rows(): ProbeDao
}

class ProbeWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result = Result.success()
}
